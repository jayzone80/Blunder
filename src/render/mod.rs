//! Complete diagnostic rendering pipeline: multi-view grids, all display modes, ID buffer,
//! 2D EDT labels, floor grid, axis gizmo, pixel grid, lattice overlay, and reference comparison.

pub mod camera;
pub mod labels;
pub mod png;
pub mod raster;
pub mod shader;
pub mod sidecar;

use std::collections::{BTreeMap, BTreeSet};

use crate::check::CheckReport;
use crate::math::{Aabb, Mat4, Vec2, Vec3};
use crate::mesh::PolyMesh;
use crate::mesh::normals::build_render_mesh;
use crate::ops::EvaluatedAsset;
use crate::render::camera::Camera;
use crate::render::labels::{
    LabelLod, analyze_id_buffer_regions, classify_label_lod, draw_badge, draw_face_corner_markers,
    draw_text, rects_overlap,
};
use crate::render::png::RgbaImage;
use crate::render::raster::{Framebuffer, RasterTri, draw_line_2d, draw_line_3d, rasterize_triangle};
use crate::render::shader::{
    CONTRAST_PALETTE, DisplayMode, build_issue_map, compute_face_color_indices, encode_id_rgb,
    shade_falloff, shade_matcap, shade_normal_rgb, shade_studio,
};
use crate::render::sidecar::{RenderSidecar, SidecarFaceEntry, SidecarLatticeLabel, SidecarView};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareMode {
    SideBySide,
    Overlay,
    Silhouette,
}

impl CompareMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "side-by-side" | "side_by_side" | "sbs" => Ok(Self::SideBySide),
            "overlay" => Ok(Self::Overlay),
            "silhouette" | "sil" => Ok(Self::Silhouette),
            other => Err(format!(
                "unknown compare mode '{other}' (valid: side-by-side, overlay, silhouette)"
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    pub views: Vec<String>,
    pub yaw_deg: Option<f64>,
    pub pitch_deg: Option<f64>,
    pub distance: Option<f64>,
    pub target: Option<Vec3>,
    pub fov_deg: f64,
    pub ortho: bool,
    pub screen_offset: [f64; 2],
    pub camera_override: Option<Camera>,
    pub mode: DisplayMode,
    pub labels: bool,
    pub max_labels: usize,
    pub ssaa: u32,
    pub bg: [u8; 4],
    pub floor_grid: bool,
    pub axis_gizmo: bool,
    pub pixel_grid: bool,
    pub normal_needles: bool,
    pub show_lattice: Option<String>,
    pub falloff_op: Option<String>,
    pub only: Vec<String>,
    pub hide: Vec<String>,
    pub focus: Vec<String>,
    pub reference: Option<RgbaImage>,
    pub compare: CompareMode,
    pub overlay_opacity: f64,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
            views: vec!["iso".to_string()],
            yaw_deg: None,
            pitch_deg: None,
            distance: None,
            target: None,
            fov_deg: 45.0,
            ortho: false,
            screen_offset: [0.0, 0.0],
            camera_override: None,
            mode: DisplayMode::Shaded,
            labels: false,
            max_labels: 60,
            ssaa: 2,
            bg: [28, 31, 38, 255],
            floor_grid: false,
            axis_gizmo: true,
            pixel_grid: false,
            normal_needles: false,
            show_lattice: None,
            falloff_op: None,
            only: Vec::new(),
            hide: Vec::new(),
            focus: Vec::new(),
            reference: None,
            compare: CompareMode::SideBySide,
            overlay_opacity: 0.5,
        }
    }
}

pub struct RenderOutput {
    pub image: RgbaImage,
    pub id_buffer_image: RgbaImage,
    pub sidecar: RenderSidecar,
}

/// Prepared scene geometry ready for rasterization and ID-buffer lookup.
pub struct SceneData {
    pub tris: Vec<RasterTri>,
    pub wire_edges: Vec<(Vec3, Vec3, bool)>,      // (a, b, faded)
    pub cage_edges: Vec<(Vec3, Vec3)>,            // cage wireframe edges
    pub face_records: Vec<SceneFaceRecord>,       // 0-indexed; ID buffer stores index + 1
    pub bounds: Aabb,
    pub normal_samples: Vec<(Vec3, Vec3)>,
}

#[derive(Debug, Clone)]
pub struct SceneFaceRecord {
    pub submesh: String,
    pub face_idx: usize,
    pub stable_id: String,
    pub created_by_op: Option<String>,
    pub corners_world: Vec<Vec3>,
    pub transform: Mat4,
}

pub fn build_scene_data(
    asset: &EvaluatedAsset,
    mode: DisplayMode,
    only: &[String],
    hide: &[String],
    focus: &[String],
    falloff_op: Option<&str>,
    check_report: Option<&CheckReport>,
) -> SceneData {
    let only_set: BTreeSet<&str> = only.iter().map(|s| s.as_str()).collect();
    let hide_set: BTreeSet<&str> = hide.iter().map(|s| s.as_str()).collect();
    let focus_set: BTreeSet<&str> = focus.iter().map(|s| s.as_str()).collect();
    let issues = check_report.map(build_issue_map).unwrap_or_default();

    let mut tris = Vec::new();
    let mut wire_edges = Vec::new();
    let mut cage_edges = Vec::new();
    let mut face_records = Vec::new();
    let mut bounds = Aabb::EMPTY;
    let mut normal_samples = Vec::new();

    let is_visible = |name: &str| -> bool {
        if !only_set.is_empty() && !only_set.contains(name) {
            return false;
        }
        !hide_set.contains(name)
    };

    // Helper to add a submesh instance (identity or transformed)
    let mut add_instance = |sub_idx: usize,
                            sub_name: &str,
                            mesh: &PolyMesh,
                            cage_mesh: Option<&PolyMesh>,
                            mat_override: Option<&str>,
                            xform: Mat4,
                            falloff_map: Option<&BTreeMap<usize, f64>>| {
        let faded = !focus_set.is_empty() && !focus_set.contains(sub_name);
        let mat_name = mat_override.or(mesh.material.as_deref());
        let (mat_color, metallic, roughness) = mat_name
            .and_then(|mn| asset.materials.get(mn))
            .map(|m| (m.base_color, m.metallic, m.roughness))
            .unwrap_or(([0.65, 0.68, 0.72], 0.1, 0.5));

        let face_colors = if matches!(mode, DisplayMode::FaceColors) {
            compute_face_color_indices(mesh)
        } else {
            Vec::new()
        };

        let rmesh = build_render_mesh(mesh);
        let sub_issues = issues.get(sub_name);
        let sub_color = CONTRAST_PALETTE[sub_idx % CONTRAST_PALETTE.len()];
        let base_face_offset = face_records.len();

        for (fi, f) in mesh.faces.iter().enumerate() {
            let corners_world: Vec<Vec3> = f
                .verts
                .iter()
                .map(|&vi| xform.mul_point(mesh.verts[vi].pos))
                .collect();
            for &p in &corners_world {
                bounds.include(p);
            }
            face_records.push(SceneFaceRecord {
                submesh: sub_name.to_string(),
                face_idx: fi,
                stable_id: f.id.clone(),
                created_by_op: f.origin.op_id.clone(),
                corners_world,
                transform: xform,
            });
        }

        // True mesh wireframe edges (never triangulation diagonals!)
        for ek in mesh.edge_adjacency().into_keys() {
            let a = xform.mul_point(mesh.verts[mesh.vert_index[&ek.a]].pos);
            let b = xform.mul_point(mesh.verts[mesh.vert_index[&ek.b]].pos);
            wire_edges.push((a, b, faded));
        }

        if let Some(cm) = cage_mesh {
            for ek in cm.edge_adjacency().into_keys() {
                let a = xform.mul_point(cm.verts[cm.vert_index[&ek.a]].pos);
                let b = xform.mul_point(cm.verts[cm.vert_index[&ek.b]].pos);
                cage_edges.push((a, b));
            }
        }

        // Normal matrix (inverse-transpose of upper 3x3; simplified via mul_dir on normalized vectors for uniform/rigid xforms)
        let normal_xform = xform.inverse().map(|inv| inv.transpose()).unwrap_or(xform);
        for (vi, &p) in rmesh.positions.iter().enumerate() {
            let wp = xform.mul_point(p);
            let wn = normal_xform.mul_dir(rmesh.normals[vi]).normalized();
            normal_samples.push((wp, wn));
        }

        let flip = xform.det3() < 0.0;
        for (ti, tri_idx) in rmesh.triangles.iter().enumerate() {
            let fi = rmesh.tri_face[ti];
            let face_id_val = (base_face_offset + fi + 1) as u32;
            let [i0, i1, i2] = if flip {
                [tri_idx[0] as usize, tri_idx[2] as usize, tri_idx[1] as usize]
            } else {
                [tri_idx[0] as usize, tri_idx[1] as usize, tri_idx[2] as usize]
            };
            let p = [
                xform.mul_point(rmesh.positions[i0]),
                xform.mul_point(rmesh.positions[i1]),
                xform.mul_point(rmesh.positions[i2]),
            ];
            let n = [
                normal_xform.mul_dir(rmesh.normals[i0]).normalized(),
                normal_xform.mul_dir(rmesh.normals[i1]).normalized(),
                normal_xform.mul_dir(rmesh.normals[i2]).normalized(),
            ];
            let base_color = match mode {
                DisplayMode::Submesh => sub_color,
                DisplayMode::FaceColors => CONTRAST_PALETTE[face_colors[fi] % CONTRAST_PALETTE.len()],
                _ => mat_color,
            };
            let vert_weights = if let Some(fm) = falloff_map {
                [
                    fm.get(&rmesh.source_vert[i0]).copied().unwrap_or(0.0),
                    fm.get(&rmesh.source_vert[i1]).copied().unwrap_or(0.0),
                    fm.get(&rmesh.source_vert[i2]).copied().unwrap_or(0.0),
                ]
            } else {
                [0.0; 3]
            };
            let issue_level = sub_issues
                .and_then(|m| m.get(&mesh.faces[fi].id).copied())
                .unwrap_or(0);

            tris.push(RasterTri {
                p,
                n,
                face_id_val,
                base_color,
                metallic,
                roughness,
                vert_weights,
                issue_level,
                faded,
            });
        }
    };

    let instanced_submeshes: BTreeSet<&str> = asset
        .instances
        .iter()
        .map(|i| i.submesh.as_str())
        .collect();

    for (si, sub) in asset.submeshes.iter().enumerate() {
        if instanced_submeshes.contains(sub.name.as_str()) {
            continue;
        }
        if !is_visible(&sub.name) {
            continue;
        }
        let mesh = if matches!(mode, DisplayMode::Cage) {
            &sub.cage
        } else {
            &sub.evaluated
        };
        let cage_opt = if matches!(mode, DisplayMode::CageEval) {
            Some(&sub.cage)
        } else {
            None
        };
        let fmap = falloff_op.and_then(|op| sub.falloff_maps.get(op)).or_else(|| {
            if matches!(mode, DisplayMode::Falloff) {
                sub.falloff_maps.values().next_back()
            } else {
                None
            }
        });
        add_instance(si, &sub.name, mesh, cage_opt, None, Mat4::IDENTITY, fmap);
    }

    for (ii, inst) in asset.instances.iter().enumerate() {
        if !is_visible(&inst.name) && !is_visible(&inst.submesh) {
            continue;
        }
        if let Some(sub) = asset.submesh(&inst.submesh) {
            let mesh = if matches!(mode, DisplayMode::Cage) {
                &sub.cage
            } else {
                &sub.evaluated
            };
            let cage_opt = if matches!(mode, DisplayMode::CageEval) {
                Some(&sub.cage)
            } else {
                None
            };
            add_instance(
                asset.submeshes.len() + ii,
                &inst.name,
                mesh,
                cage_opt,
                inst.material.as_deref(),
                inst.matrix,
                None,
            );
        }
    }

    if bounds.is_empty() {
        bounds = Aabb {
            min: Vec3::new(-0.5, -0.5, -0.5),
            max: Vec3::new(0.5, 0.5, 0.5),
        };
    }

    SceneData {
        tris,
        wire_edges,
        cage_edges,
        face_records,
        bounds,
        normal_samples,
    }
}

/// Render a single viewport cell (visible image + exact 1x1 ID buffer + sidecar view metadata).
#[allow(clippy::too_many_arguments)]
pub fn render_single_view(
    asset: &EvaluatedAsset,
    scene: &SceneData,
    cam: &Camera,
    view_name: &str,
    cell_w: u32,
    cell_h: u32,
    viewport_offset: [u32; 2],
    opts: &RenderOptions,
) -> (RgbaImage, Vec<u32>, SidecarView) {
    let bg = if matches!(opts.mode, DisplayMode::Silhouette) {
        [255, 255, 255, 255]
    } else {
        opts.bg
    };

    // 1. Exact 1x1 native ID buffer pass (no AA, no blending, exact top-left fill rule)
    let mut id_fb = Framebuffer::new(cell_w, cell_h, [0, 0, 0, 255]);
    let vp_1x = cam.view_proj(cell_w, cell_h);
    let cull = !matches!(opts.mode, DisplayMode::Orientation);
    for tri in &scene.tris {
        if tri.faded {
            continue;
        }
        rasterize_triangle(&mut id_fb, tri, &vp_1x, cull, false, true, |_, _, _, _| [0; 4]);
    }

    // 2. Visible color pass (optionally SSAA super-sampled)
    let ssaa = opts.ssaa.clamp(1, 2);
    let rw = cell_w * ssaa;
    let rh = cell_h * ssaa;
    let mut fb = Framebuffer::new(rw, rh, bg);
    let view_m = cam.view_matrix();
    let vp = cam.view_proj(rw, rh);
    let eye = cam.eye();

    if opts.floor_grid && !matches!(opts.mode, DisplayMode::Silhouette) {
        draw_floor_grid(&mut fb, &vp, scene.bounds);
    }

    if !matches!(opts.mode, DisplayMode::Wireframe | DisplayMode::Cage) {
        for tri in &scene.tris {
            if tri.faded {
                continue;
            }
            let mode = opts.mode;
            rasterize_triangle(
                &mut fb,
                tri,
                &vp,
                cull,
                true,
                false,
                |bary, world_p, world_n, is_back| match mode {
                    DisplayMode::Silhouette => [12, 12, 16, 255],
                    DisplayMode::Matcap => {
                        let vn = view_m.mul_dir(world_n).normalized();
                        shade_matcap(vn)
                    }
                    DisplayMode::Normals => shade_normal_rgb(world_n),
                    DisplayMode::Orientation => {
                        if is_back {
                            [235, 32, 32, 255]
                        } else {
                            let ndl = world_n.dot(Vec3::new(0.4, 0.7, 0.6).normalized()).max(0.0);
                            let g = (110.0 + 110.0 * ndl) as u8;
                            [g / 2 + 45, g / 2 + 65, g, 255]
                        }
                    }
                    DisplayMode::Falloff => {
                        let w = tri.vert_weights[0] * bary[0]
                            + tri.vert_weights[1] * bary[1]
                            + tri.vert_weights[2] * bary[2];
                        let ndl = world_n.dot(Vec3::new(0.5, 0.7, 0.6).normalized());
                        shade_falloff(w, ndl)
                    }
                    DisplayMode::Issues => {
                        let vdir = (eye - world_p).normalized();
                        match tri.issue_level {
                            2 => shade_studio(world_n, vdir, [0.95, 0.16, 0.14], 0.0, 0.5),
                            1 => shade_studio(world_n, vdir, [0.96, 0.68, 0.12], 0.0, 0.5),
                            _ => shade_studio(world_n, vdir, [0.55, 0.58, 0.62], 0.0, 0.65),
                        }
                    }
                    _ => {
                        let vdir = (eye - world_p).normalized();
                        shade_studio(world_n, vdir, tri.base_color, tri.metallic, tri.roughness)
                    }
                },
            );
        }
    }

    // Wireframe & faded focus overlays
    let draw_wire = matches!(
        opts.mode,
        DisplayMode::Wireframe | DisplayMode::ShadedWireframe | DisplayMode::Cage
    );
    for &(a, b, faded) in &scene.wire_edges {
        if faded {
            draw_line_3d(&mut fb, a, b, &vp, [140, 150, 170, 95], true, 0.002, 1);
        } else if draw_wire {
            let col = if matches!(opts.mode, DisplayMode::Wireframe | DisplayMode::Cage) {
                [215, 225, 240, 255]
            } else {
                [20, 24, 30, 180]
            };
            let dt = !matches!(opts.mode, DisplayMode::Wireframe | DisplayMode::Cage);
            draw_line_3d(&mut fb, a, b, &vp, col, dt, 0.0025, 1);
        }
    }

    if matches!(opts.mode, DisplayMode::CageEval) {
        for &(a, b) in &scene.cage_edges {
            draw_line_3d(&mut fb, a, b, &vp, [255, 170, 35, 210], false, 0.003, 1);
        }
    }

    if opts.normal_needles || matches!(opts.mode, DisplayMode::Normals) {
        let len = (scene.bounds.radius() * 0.08).max(0.01);
        for &(p, n) in scene.normal_samples.iter().step_by((scene.normal_samples.len() / 250).max(1)) {
            draw_line_3d(&mut fb, p, p + n * len, &vp, [80, 235, 255, 210], true, 0.002, 1);
        }
    }

    // Lattice wireframe overlay (drawn before downsample)
    let mut lattice_labels = Vec::new();
    if let Some(ref lat_name) = opts.show_lattice {
        let lat_opt = asset
            .asset_lattices
            .get(lat_name)
            .or_else(|| asset.submeshes.iter().find_map(|s| s.lattices.get(lat_name)));
        if let Some(lat) = lat_opt {
            let [nu, nv, nw] = lat.res;
            let lcol = [255, 195, 40, 230];
            for i in 0..nu {
                for j in 0..nv {
                    for k in 0..nw {
                        let p = lat.deformed_points[lat.idx(i, j, k)];
                        if i + 1 < nu {
                            draw_line_3d(
                                &mut fb,
                                p,
                                lat.deformed_points[lat.idx(i + 1, j, k)],
                                &vp,
                                lcol,
                                false,
                                0.0,
                                ssaa as i32,
                            );
                        }
                        if j + 1 < nv {
                            draw_line_3d(
                                &mut fb,
                                p,
                                lat.deformed_points[lat.idx(i, j + 1, k)],
                                &vp,
                                lcol,
                                false,
                                0.0,
                                ssaa as i32,
                            );
                        }
                        if k + 1 < nw {
                            draw_line_3d(
                                &mut fb,
                                p,
                                lat.deformed_points[lat.idx(i, j, k + 1)],
                                &vp,
                                lcol,
                                false,
                                0.0,
                                ssaa as i32,
                            );
                        }
                    }
                }
            }
        }
    }

    let mut img = fb.downsample_color(ssaa);

    // Draw lattice point markers & labels at native resolution
    if let Some(ref lat_name) = opts.show_lattice {
        let lat_opt = asset
            .asset_lattices
            .get(lat_name)
            .or_else(|| asset.submeshes.iter().find_map(|s| s.lattices.get(lat_name)));
        if let Some(lat) = lat_opt {
            let [nu, nv, nw] = lat.res;
            let mut placed_lat_boxes: Vec<[i32; 4]> = Vec::new();
            for i in 0..nu {
                for j in 0..nv {
                    for k in 0..nw {
                        let p = lat.deformed_points[lat.idx(i, j, k)];
                        if let Some((px, py, _)) = cam.project_world(p, cell_w, cell_h) {
                            let cx = px.round() as i32;
                            let cy = py.round() as i32;
                            img.fill_rect(cx - 3, cy - 3, 7, 7, [255, 200, 30, 255]);
                            let lbl = format!("{lat_name}[{i},{j},{k}]");
                            let short = format!("[{i},{j},{k}]");
                            let bx = [cx - 24, cy - 16, cx + 24, cy - 2];
                            if !placed_lat_boxes.iter().any(|&b| rects_overlap(b, bx)) {
                                let drawn = draw_badge(
                                    &mut img,
                                    cx,
                                    cy - 10,
                                    &short,
                                    1,
                                    [40, 30, 10, 220],
                                    [255, 230, 120, 255],
                                );
                                placed_lat_boxes.push(drawn);
                            }
                            lattice_labels.push(SidecarLatticeLabel {
                                label: lbl,
                                lattice: lat_name.clone(),
                                coords: [i, j, k],
                                px: [px + viewport_offset[0] as f64, py + viewport_offset[1] as f64],
                            });
                        }
                    }
                }
            }
        }
    }

    // 3. Analyze ID buffer regions & draw 2D EDT face labels (if `--labels` enabled)
    let regions = analyze_id_buffer_regions(&id_fb.id_buf, cell_w, cell_h);

    // Sort visible faces by visible pixel area descending (deterministic tie-break by id_val)
    let mut visible_ids: Vec<u32> = regions.keys().copied().collect();
    visible_ids.sort_by(|a, b| {
        regions[b]
            .visible_pixels
            .cmp(&regions[a].visible_pixels)
            .then_with(|| a.cmp(b))
    });

    let mut alias_by_id: BTreeMap<u32, String> = BTreeMap::new();
    let mut labeled_by_id: BTreeMap<u32, [u32; 2]> = BTreeMap::new();
    let mut visible_aliases: Vec<String> = Vec::new();
    let mut placed_boxes: Vec<[i32; 4]> = Vec::new();

    for (rank, &id_val) in visible_ids.iter().enumerate() {
        let alias = format!("f{}", rank + 1);
        alias_by_id.insert(id_val, alias.clone());

        if opts.labels && visible_aliases.len() < opts.max_labels {
            let reg = &regions[&id_val];
            let lod = classify_label_lod(reg.visible_pixels, reg.max_inscribed_r);
            if lod != LabelLod::Small {
                let rec = &scene.face_records[(id_val - 1) as usize];
                let scale = if cell_w >= 1000 { 2 } else { 1 };
                let (tw, th) = crate::render::labels::text_size(&alias, scale);
                let bw = tw + 6 * scale;
                let bh = th + 4 * scale;
                let cx = reg.best_px as i32;
                let cy = reg.best_py as i32;
                let cand = [cx - bw / 2 - 2, cy - bh / 2 - 2, cx + bw / 2 + 2, cy + bh / 2 + 2];

                if !placed_boxes.iter().any(|&b| rects_overlap(b, cand)) {
                    // Project face corners for Large/Medium corner markers
                    let corners_2d: Vec<Vec2> = rec
                        .corners_world
                        .iter()
                        .filter_map(|&cp| cam.project_world(cp, cell_w, cell_h))
                        .map(|(x, y, _)| Vec2::new(x, y))
                        .collect();
                    draw_face_corner_markers(
                        &mut img,
                        lod,
                        &corners_2d,
                        Vec2::new(reg.best_px as f64, reg.best_py as f64),
                    );
                    let box_drawn = draw_badge(
                        &mut img,
                        cx,
                        cy,
                        &alias,
                        scale,
                        [18, 22, 32, 230],
                        [255, 255, 255, 255],
                    );
                    placed_boxes.push(box_drawn);
                    labeled_by_id.insert(id_val, [reg.best_px, reg.best_py]);
                    visible_aliases.push(alias);
                }
            }
        }
    }

    // Optional pixel coordinate grid
    if opts.pixel_grid {
        draw_pixel_grid(&mut img, viewport_offset);
    }

    // Optional XYZ axis gizmo in bottom-left corner
    if opts.axis_gizmo && !matches!(opts.mode, DisplayMode::Silhouette) {
        draw_axis_gizmo(&mut img, cam);
    }

    // Build sidecar face table (all faces in scene order, 1-based id_val)
    let mut face_table = Vec::with_capacity(scene.face_records.len());
    for (idx, rec) in scene.face_records.iter().enumerate() {
        let id_val = (idx + 1) as u32;
        let visible_pixels = regions.get(&id_val).map(|r| r.visible_pixels).unwrap_or(0);
        let label_px = labeled_by_id
            .get(&id_val)
            .map(|p| [p[0] + viewport_offset[0], p[1] + viewport_offset[1]]);
        face_table.push(SidecarFaceEntry {
            id_val,
            alias: alias_by_id.get(&id_val).cloned(),
            labeled: label_px.is_some(),
            submesh: rec.submesh.clone(),
            stable_id: rec.stable_id.clone(),
            created_by_op: rec.created_by_op.clone(),
            visible_pixels,
            label_px,
        });
    }

    let sidecar_view = SidecarView {
        name: view_name.to_string(),
        viewport: [viewport_offset[0], viewport_offset[1], cell_w, cell_h],
        camera: cam.clone(),
        face_table,
        visible_aliases,
        lattice_labels,
    };

    (img, id_fb.id_buf, sidecar_view)
}

/// Top-level render entry point handling single view, multi-view grid, ID buffer PNG, and reference comparison.
pub fn render_asset(
    asset: &EvaluatedAsset,
    opts: &RenderOptions,
    check_report: Option<&CheckReport>,
) -> Result<RenderOutput, String> {
    let scene = build_scene_data(
        asset,
        opts.mode,
        &opts.only,
        &opts.hide,
        &opts.focus,
        opts.falloff_op.as_deref(),
        check_report,
    );

    let view_list = if opts.views.is_empty() {
        vec!["iso".to_string()]
    } else {
        opts.views.clone()
    };

    let n_views = view_list.len();
    let cols: u32 = match n_views {
        1 => 1,
        2 => 2,
        3 | 4 => 2,
        5 | 6 => 3,
        _ => (n_views as f64).sqrt().ceil() as u32,
    };
    let rows: u32 = (n_views as u32).div_ceil(cols);
    let cell_w = opts.width;
    let cell_h = opts.height;
    let total_w = cell_w * cols;
    let total_h = cell_h * rows;

    let mut composite = RgbaImage::new(total_w, total_h, opts.bg);
    let mut id_img = RgbaImage::new(total_w, total_h, [0, 0, 0, 255]);
    let mut sidecar_views = Vec::with_capacity(n_views);

    for (vi, vname) in view_list.iter().enumerate() {
        let col = (vi as u32) % cols;
        let row = (vi as u32) / cols;
        let ox = col * cell_w;
        let oy = row * cell_h;

        let mut cam = if let Some(ref ov) = opts.camera_override {
            ov.clone()
        } else {
            Camera::from_preset(vname, scene.bounds, opts.fov_deg, opts.ortho)?
        };
        if let Some(yaw) = opts.yaw_deg {
            cam.yaw_deg = yaw;
        }
        if let Some(pitch) = opts.pitch_deg {
            cam.pitch_deg = pitch;
        }
        if let Some(dist) = opts.distance {
            cam.distance = dist;
            cam.ortho_half_height = dist * (cam.fov_deg * 0.5).to_radians().tan();
        }
        if let Some(tgt) = opts.target {
            cam.target = tgt;
        }
        if opts.screen_offset != [0.0, 0.0] {
            cam.screen_offset = opts.screen_offset;
        }

        let (mut cell_img, cell_id, sv) =
            render_single_view(asset, &scene, &cam, vname, cell_w, cell_h, [ox, oy], opts);

        if n_views > 1 {
            // Draw cell title banner & subtle divider border
            draw_badge(
                &mut cell_img,
                40,
                14,
                vname,
                1,
                [15, 18, 24, 210],
                [235, 240, 250, 255],
            );
            for x in 0..cell_w {
                cell_img.set_pixel(x, 0, [60, 65, 78, 255]);
            }
            for y in 0..cell_h {
                cell_img.set_pixel(0, y, [60, 65, 78, 255]);
            }
        }

        composite.blit(ox, oy, &cell_img);
        for y in 0..cell_h {
            for x in 0..cell_w {
                let id_val = cell_id[(y as usize) * (cell_w as usize) + (x as usize)];
                id_img.set_pixel(ox + x, oy + y, encode_id_rgb(id_val));
            }
        }
        sidecar_views.push(sv);
    }

    // Optional reference image comparison
    if let Some(ref ref_img) = opts.reference {
        composite = apply_reference_compare(&composite, &id_img, ref_img, opts.compare, opts.overlay_opacity);
    }

    let sidecar = RenderSidecar {
        asset: asset.name.clone(),
        geometry_hash: asset.geometry_hash.clone(),
        width: composite.width,
        height: composite.height,
        only: opts.only.clone(),
        hide: opts.hide.clone(),
        views: sidecar_views,
    };

    Ok(RenderOutput {
        image: composite,
        id_buffer_image: id_img,
        sidecar,
    })
}

fn apply_reference_compare(
    render: &RgbaImage,
    id_img: &RgbaImage,
    reference: &RgbaImage,
    mode: CompareMode,
    opacity: f64,
) -> RgbaImage {
    let ref_scaled = reference.resize_bilinear(render.width, render.height);
    match mode {
        CompareMode::SideBySide => {
            let mut out = RgbaImage::new(render.width * 2, render.height, [20, 20, 24, 255]);
            out.blit(0, 0, &ref_scaled);
            out.blit(render.width, 0, render);
            draw_badge(&mut out, 50, 14, "REFERENCE", 1, [15, 18, 24, 220], [255, 255, 255, 255]);
            draw_badge(
                &mut out,
                render.width as i32 + 40,
                14,
                "MODEL",
                1,
                [15, 18, 24, 220],
                [255, 255, 255, 255],
            );
            out
        }
        CompareMode::Overlay => {
            let a = opacity.clamp(0.0, 1.0);
            let mut out = ref_scaled;
            for y in 0..render.height {
                for x in 0..render.width {
                    let id = crate::render::shader::decode_id_rgb(id_img.get_pixel(x, y));
                    if id != 0 {
                        let mut p = render.get_pixel(x, y);
                        p[3] = (a * 255.0).round() as u8;
                        out.blend_pixel(x, y, p);
                    }
                }
            }
            out
        }
        CompareMode::Silhouette => {
            // Draw crisp bright-magenta model silhouette outline over the reference image
            let mut out = ref_scaled;
            let w = render.width;
            let h = render.height;
            let is_fg = |x: u32, y: u32| -> bool {
                crate::render::shader::decode_id_rgb(id_img.get_pixel(x, y)) != 0
            };
            for y in 1..h.saturating_sub(1) {
                for x in 1..w.saturating_sub(1) {
                    if is_fg(x, y)
                        && (!is_fg(x - 1, y)
                            || !is_fg(x + 1, y)
                            || !is_fg(x, y - 1)
                            || !is_fg(x, y + 1))
                    {
                        out.fill_rect(x as i32 - 1, y as i32 - 1, 3, 3, [255, 40, 200, 255]);
                    }
                }
            }
            out
        }
    }
}

fn draw_floor_grid(fb: &mut Framebuffer, vp: &Mat4, bounds: Aabb) {
    let extent = bounds.radius().max(1.0).ceil() as i32 + 1;
    let y = bounds.min.y.min(0.0);
    for i in -extent..=extent {
        let f = i as f64;
        let col = if i == 0 {
            [95, 105, 125, 180]
        } else {
            [62, 68, 82, 130]
        };
        draw_line_3d(
            fb,
            Vec3::new(f, y, -(extent as f64)),
            Vec3::new(f, y, extent as f64),
            vp,
            col,
            true,
            0.0,
            1,
        );
        draw_line_3d(
            fb,
            Vec3::new(-(extent as f64), y, f),
            Vec3::new(extent as f64, y, f),
            vp,
            col,
            true,
            0.0,
            1,
        );
    }
}

fn draw_axis_gizmo(img: &mut RgbaImage, cam: &Camera) {
    let origin_x = 34.0;
    let origin_y = (img.height as f64) - 34.0;
    if origin_y < 40.0 || img.width < 80 {
        return;
    }
    let vm = cam.view_matrix();
    let axes = [
        (Vec3::X, [235, 70, 70, 255], "X"),
        (Vec3::Y, [75, 220, 95, 255], "Y"),
        (Vec3::Z, [75, 145, 245, 255], "Z"),
    ];
    for (dir, col, lbl) in axes {
        let vd = vm.mul_dir(dir).normalized();
        let ex = origin_x + vd.x * 22.0;
        let ey = origin_y - vd.y * 22.0;
        draw_line_2d(img, origin_x, origin_y, ex, ey, col, 2);
        draw_text(img, (ex + 3.0) as i32, (ey - 4.0) as i32, lbl, 1, col);
    }
}

fn draw_pixel_grid(img: &mut RgbaImage, offset: [u32; 2]) {
    let step = if img.width >= 800 { 100 } else { 50 };
    let line_col = [200, 210, 230, 65];
    let txt_col = [220, 230, 245, 180];
    let mut x = step;
    while x < img.width {
        for y in 0..img.height {
            img.blend_pixel(x, y, line_col);
        }
        draw_text(img, x as i32 + 2, 3, &format!("{}", x + offset[0]), 1, txt_col);
        x += step;
    }
    let mut y = step;
    while y < img.height {
        for x in 0..img.width {
            img.blend_pixel(x, y, line_col);
        }
        draw_text(img, 3, y as i32 + 2, &format!("{}", y + offset[1]), 1, txt_col);
        y += step;
    }
}
