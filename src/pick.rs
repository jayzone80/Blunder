//! Visual selection (`pick`): translates render aliases (`f3`, `f3.v2`, `f3.e1`), pixel coordinates,
//! rectangles, lassos, or 3D rays into canonical stable DSL references + confirmation renders (§3.4, §5.4).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::export::json::JsonValue;
use crate::math::{Ray, Vec2, Vec3, levenshtein, point_segment_dist_2d};
use crate::mesh::id::{FaceCornerRef, parse_face_corner_ref};
use crate::mesh::select::{expand_edge_loop, expand_edge_ring};
use crate::mesh::triangulate::triangulate_face_corners;
use crate::mesh::{EdgeKey, PolyMesh};
use crate::ops::EvaluatedAsset;
use crate::render::camera::Camera;
use crate::render::labels::draw_badge;
use crate::render::raster::{Framebuffer, draw_line_2d, draw_line_3d, rasterize_triangle};
use crate::render::shader::DisplayMode;
use crate::render::sidecar::{RenderSidecar, SidecarView};
use crate::render::{RenderOptions, build_scene_data, render_single_view};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickMode {
    Face,
    Edge,
    Vertex,
    Loop,
    Ring,
    Through,
}

impl PickMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "face" => Ok(Self::Face),
            "edge" => Ok(Self::Edge),
            "vertex" | "vert" => Ok(Self::Vertex),
            "loop" => Ok(Self::Loop),
            "ring" => Ok(Self::Ring),
            "through" => Ok(Self::Through),
            other => Err(format!(
                "unknown pick mode '{other}' (valid: face, edge, vertex, loop, ring, through)"
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub enum PickQuery {
    Label(String),
    Pixel(f64, f64),
    Rect(f64, f64, f64, f64),
    Lasso(Vec<[f64; 2]>),
    Ray { origin: Vec3, dir: Vec3 },
}

#[derive(Debug, Clone)]
pub struct PickOptions {
    pub query: PickQuery,
    pub mode: Option<PickMode>,
    pub cell: Option<String>,
    pub radius_px: f64,
    pub only: Vec<String>,
    pub hide: Vec<String>,
    pub confirm_path: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone)]
pub struct PickCandidate {
    pub kind: String, // "face" | "edge" | "vertex"
    pub stable_id: String,
    pub canonical_id: String,
    pub submesh: String,
    pub created_by_op: Option<String>,
    pub world_pos: Vec3,
    pub normal: Vec3,
    pub dist_px: f64,
    pub matching_groups: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PickResult {
    pub stale_sidecar_warning: Option<String>,
    pub dsl_snippet: String,
    pub candidates: Vec<PickCandidate>,
    pub expanded_edges: Vec<String>,
    pub confirm_written: Option<String>,
}

impl PickResult {
    pub fn format_text(&self) -> String {
        let mut out = String::new();
        if let Some(ref w) = self.stale_sidecar_warning {
            out.push_str(&format!("WARNING: {w}\n"));
        }
        out.push_str(&format!("dsl: {}\n", self.dsl_snippet));
        if !self.expanded_edges.is_empty() {
            out.push_str(&format!(
                "expanded ({} edges): {}\n",
                self.expanded_edges.len(),
                self.expanded_edges
                    .iter()
                    .take(8)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        for (i, c) in self.candidates.iter().enumerate() {
            out.push_str(&format!(
                "  [{}] {} `{}` (submesh `{}`, dist={:.1}px, pos=[{:.4}, {:.4}, {:.4}], normal=[{:.3}, {:.3}, {:.3}])",
                i + 1,
                c.kind,
                c.stable_id,
                c.submesh,
                c.dist_px,
                c.world_pos.x,
                c.world_pos.y,
                c.world_pos.z,
                c.normal.x,
                c.normal.y,
                c.normal.z
            ));
            if let Some(ref op) = c.created_by_op {
                out.push_str(&format!(" origin=`{op}`"));
            }
            if !c.matching_groups.is_empty() {
                out.push_str(&format!(" groups=[@{}]", c.matching_groups.join(", @")));
            }
            out.push('\n');
        }
        if let Some(ref cp) = self.confirm_written {
            out.push_str(&format!("confirm: wrote {cp}\n"));
        }
        out
    }

    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        if let Some(ref w) = self.stale_sidecar_warning {
            m.insert("stale_warning".to_string(), w.clone().into());
        }
        m.insert("dsl".to_string(), self.dsl_snippet.clone().into());
        if !self.expanded_edges.is_empty() {
            m.insert(
                "expanded_edges".to_string(),
                JsonValue::Array(self.expanded_edges.iter().cloned().map(Into::into).collect()),
            );
        }
        let cands: Vec<JsonValue> = self
            .candidates
            .iter()
            .map(|c| {
                let mut cm = BTreeMap::new();
                cm.insert("kind".to_string(), c.kind.clone().into());
                cm.insert("stable_id".to_string(), c.stable_id.clone().into());
                cm.insert("canonical_id".to_string(), c.canonical_id.clone().into());
                cm.insert("submesh".to_string(), c.submesh.clone().into());
                if let Some(ref op) = c.created_by_op {
                    cm.insert("created_by_op".to_string(), op.clone().into());
                }
                cm.insert(
                    "world_pos".to_string(),
                    JsonValue::Array(c.world_pos.to_array().into_iter().map(Into::into).collect()),
                );
                cm.insert(
                    "normal".to_string(),
                    JsonValue::Array(c.normal.to_array().into_iter().map(Into::into).collect()),
                );
                cm.insert("dist_px".to_string(), c.dist_px.into());
                cm.insert(
                    "matching_groups".to_string(),
                    JsonValue::Array(c.matching_groups.iter().cloned().map(Into::into).collect()),
                );
                cm.into()
            })
            .collect();
        m.insert("candidates".to_string(), JsonValue::Array(cands));
        if let Some(ref cp) = self.confirm_written {
            m.insert("confirm".to_string(), cp.clone().into());
        }
        m.into()
    }
}

pub fn run_pick(
    asset: &EvaluatedAsset,
    sidecar: Option<&RenderSidecar>,
    opts: &PickOptions,
) -> Result<PickResult, String> {
    let stale_warning = sidecar.and_then(|sc| {
        if sc.geometry_hash != asset.geometry_hash {
            Some(format!(
                "sidecar geometry_hash ({}) does not match current mesh ({}); re-render before relying on aliases",
                &sc.geometry_hash[..12.min(sc.geometry_hash.len())],
                &asset.geometry_hash[..12.min(asset.geometry_hash.len())]
            ))
        } else {
            None
        }
    });

    let effective_only = if !opts.only.is_empty() {
        opts.only.clone()
    } else {
        sidecar.map(|s| s.only.clone()).unwrap_or_default()
    };
    let effective_hide = if !opts.hide.is_empty() {
        opts.hide.clone()
    } else {
        sidecar.map(|s| s.hide.clone()).unwrap_or_default()
    };

    let (candidates, expanded_edges, dsl_snippet, view_for_confirm) = match &opts.query {
        PickQuery::Label(raw_lbl) => {
            let sc = sidecar.ok_or_else(|| {
                "picking by `--label` requires `--sidecar <render.meta.json>`".to_string()
            })?;
            let view = select_sidecar_view(sc, opts.cell.as_deref())?;
            pick_by_label(asset, view, raw_lbl, opts.mode)?
        }
        PickQuery::Pixel(gx, gy) => {
            let sc = sidecar.ok_or_else(|| {
                "picking by `--pixel` requires `--sidecar <render.meta.json>`".to_string()
            })?;
            let view = select_sidecar_view_for_pixel(sc, opts.cell.as_deref(), *gx, *gy)?;
            let lx = gx - view.viewport[0] as f64;
            let ly = gy - view.viewport[1] as f64;
            let mode = opts.mode.unwrap_or(PickMode::Face);
            pick_by_pixel(
                asset,
                view,
                lx,
                ly,
                mode,
                opts.radius_px,
                &effective_only,
                &effective_hide,
            )?
        }
        PickQuery::Rect(x0, y0, x1, y1) => {
            let sc = sidecar.ok_or_else(|| {
                "picking by `--rect` requires `--sidecar <render.meta.json>`".to_string()
            })?;
            let view = select_sidecar_view_for_pixel(sc, opts.cell.as_deref(), *x0, *y0)?;
            let mode = opts.mode.unwrap_or(PickMode::Face);
            pick_by_region(
                asset,
                view,
                |px, py| {
                    px >= x0.min(*x1) && px <= x0.max(*x1) && py >= y0.min(*y1) && py <= y0.max(*y1)
                },
                mode,
                &effective_only,
                &effective_hide,
            )?
        }
        PickQuery::Lasso(poly) => {
            let sc = sidecar.ok_or_else(|| {
                "picking by `--lasso` requires `--sidecar <render.meta.json>`".to_string()
            })?;
            let p0 = poly.first().copied().unwrap_or([0.0, 0.0]);
            let view = select_sidecar_view_for_pixel(sc, opts.cell.as_deref(), p0[0], p0[1])?;
            let mode = opts.mode.unwrap_or(PickMode::Face);
            pick_by_region(
                asset,
                view,
                |px, py| point_in_polygon(px, py, poly),
                mode,
                &effective_only,
                &effective_hide,
            )?
        }
        PickQuery::Ray { origin, dir } => {
            let ray = Ray::new(*origin, *dir);
            let mode = opts.mode.unwrap_or(PickMode::Face);
            pick_by_ray(asset, ray, mode, &effective_only, &effective_hide)?
        }
    };

    let confirm_written = if let Some(ref confirm_path) = opts.confirm_path {
        let cam = view_for_confirm
            .as_ref()
            .map(|v| v.camera.clone())
            .unwrap_or_else(|| {
                let scene = build_scene_data(
                    asset,
                    DisplayMode::Shaded,
                    &effective_only,
                    &effective_hide,
                    &[],
                    None,
                    None,
                );
                Camera::from_preset("iso", scene.bounds, 45.0, false).unwrap()
            });
        let (cw, ch) = view_for_confirm
            .as_ref()
            .map(|v| (v.viewport[2], v.viewport[3]))
            .unwrap_or((800, 600));
        render_confirm_image(
            asset,
            &cam,
            cw,
            ch,
            &candidates,
            &expanded_edges,
            &effective_only,
            &effective_hide,
            confirm_path,
        )?;
        Some(confirm_path.display().to_string())
    } else {
        None
    };

    Ok(PickResult {
        stale_sidecar_warning: stale_warning,
        dsl_snippet,
        candidates,
        expanded_edges,
        confirm_written,
    })
}

fn select_sidecar_view<'a>(
    sc: &'a RenderSidecar,
    cell: Option<&str>,
) -> Result<&'a SidecarView, String> {
    if sc.views.is_empty() {
        return Err("sidecar contains no views".to_string());
    }
    let Some(c) = cell else {
        return Ok(&sc.views[0]);
    };
    if let Ok(idx) = c.parse::<usize>()
        && let Some(v) = sc.views.get(idx)
    {
        return Ok(v);
    }
    sc.views
        .iter()
        .find(|v| v.name.eq_ignore_ascii_case(c))
        .ok_or_else(|| {
            let names: Vec<&str> = sc.views.iter().map(|v| v.name.as_str()).collect();
            format!("unknown view cell '{c}' (available: {})", names.join(", "))
        })
}

fn select_sidecar_view_for_pixel<'a>(
    sc: &'a RenderSidecar,
    cell: Option<&str>,
    gx: f64,
    gy: f64,
) -> Result<&'a SidecarView, String> {
    if cell.is_some() {
        return select_sidecar_view(sc, cell);
    }
    for v in &sc.views {
        let [vx, vy, vw, vh] = v.viewport;
        if gx >= vx as f64
            && gx < (vx + vw) as f64
            && gy >= vy as f64
            && gy < (vy + vh) as f64
        {
            return Ok(v);
        }
    }
    Ok(&sc.views[0])
}

#[allow(clippy::type_complexity)]
fn pick_by_label(
    asset: &EvaluatedAsset,
    view: &SidecarView,
    raw_lbl: &str,
    mode_override: Option<PickMode>,
) -> Result<(Vec<PickCandidate>, Vec<String>, String, Option<SidecarView>), String> {
    let parsed = parse_face_corner_ref(raw_lbl);
    let base_alias = match parsed {
        FaceCornerRef::Face(f) => f,
        FaceCornerRef::Vertex { face_id, .. } => face_id,
        FaceCornerRef::Edge { face_id, .. } => face_id,
    };

    // Validate against the list of aliases actually labeled in this render!
    if !view.visible_aliases.iter().any(|a| a == base_alias) {
        let mut ranked: Vec<(usize, &String)> = view
            .visible_aliases
            .iter()
            .map(|a| (levenshtein(base_alias, a), a))
            .collect();
        ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        let suggestions: Vec<String> = ranked.into_iter().take(5).map(|(_, a)| a.clone()).collect();
        return Err(format!(
            "unknown or unlabeled alias '{base_alias}' (from '{raw_lbl}'); visible labeled aliases nearby: [{}]",
            suggestions.join(", ")
        ));
    }

    let entry = view
        .face_table
        .iter()
        .find(|e| e.alias.as_deref() == Some(base_alias))
        .ok_or_else(|| format!("alias '{base_alias}' missing from sidecar face_table"))?;

    let sub = asset
        .submesh(&entry.submesh)
        .ok_or_else(|| format!("submesh '{}' not found in asset", entry.submesh))?;
    let mesh = &sub.evaluated;
    let &fi = mesh
        .face_index
        .get(&entry.stable_id)
        .ok_or_else(|| format!("face '{}' not found in submesh '{}'", entry.stable_id, entry.submesh))?;

    match parsed {
        FaceCornerRef::Face(_) => {
            let cand = make_face_candidate(mesh, fi, 0.0);
            let dsl = format!("faces({})", cand.stable_id);
            Ok((vec![cand], Vec::new(), dsl, Some(view.clone())))
        }
        FaceCornerRef::Vertex { corner, .. } => {
            let f = &mesh.faces[fi];
            if corner >= f.verts.len() {
                return Err(format!(
                    "corner v{corner} out of bounds for face '{base_alias}' (has {} corners)",
                    f.verts.len()
                ));
            }
            let vi = f.verts[corner];
            let cand = make_vert_candidate(mesh, vi, 0.0);
            let dsl = format!("verts({})", cand.canonical_id);
            Ok((vec![cand], Vec::new(), dsl, Some(view.clone())))
        }
        FaceCornerRef::Edge { edge, .. } => {
            let f = &mesh.faces[fi];
            if edge >= f.verts.len() {
                return Err(format!(
                    "edge e{edge} out of bounds for face '{base_alias}' (has {} edges)",
                    f.verts.len()
                ));
            }
            let va = f.verts[edge];
            let vb = f.verts[(edge + 1) % f.verts.len()];
            let ek = mesh.edge_key_from_indices(va, vb);
            let stable_face_edge = format!("{}.e{edge}", f.id);
            let cand = make_edge_candidate(mesh, &ek, Some(stable_face_edge.clone()), 0.0);

            let (expanded, dsl) = match mode_override {
                Some(PickMode::Loop) => {
                    let mut seed = BTreeSet::new();
                    seed.insert(ek);
                    let lp = expand_edge_loop(mesh, &seed);
                    (
                        lp.iter().map(EdgeKey::dsl_string).collect(),
                        format!("edges(loop({stable_face_edge}))"),
                    )
                }
                Some(PickMode::Ring) => {
                    let mut seed = BTreeSet::new();
                    seed.insert(ek);
                    let rg = expand_edge_ring(mesh, &seed);
                    (
                        rg.iter().map(EdgeKey::dsl_string).collect(),
                        format!("edges(ring({stable_face_edge}))"),
                    )
                }
                _ => (Vec::new(), format!("edges({stable_face_edge})")),
            };
            Ok((vec![cand], expanded, dsl, Some(view.clone())))
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn pick_by_pixel(
    asset: &EvaluatedAsset,
    view: &SidecarView,
    lx: f64,
    ly: f64,
    mode: PickMode,
    radius_px: f64,
    only: &[String],
    hide: &[String],
) -> Result<(Vec<PickCandidate>, Vec<String>, String, Option<SidecarView>), String> {
    let cw = view.viewport[2];
    let ch = view.viewport[3];
    if mode == PickMode::Through {
        let ray = view.camera.pixel_to_ray(lx, ly, cw, ch);
        let (cands, exp, dsl, _) = pick_by_ray(asset, ray, PickMode::Through, only, hide)?;
        return Ok((cands, exp, dsl, Some(view.clone())));
    }

    // Reconstruct exact 1x1 ID buffer using the identical rasterizer + camera
    let scene = build_scene_data(asset, DisplayMode::Shaded, only, hide, &[], None, None);
    let mut id_fb = Framebuffer::new(cw, ch, [0, 0, 0, 255]);
    let vp = view.camera.view_proj(cw, ch);
    for tri in &scene.tris {
        rasterize_triangle(&mut id_fb, tri, &vp, true, false, true, |_, _, _, _| [0; 4]);
    }

    let ix = lx.floor() as i32;
    let iy = ly.floor() as i32;
    let mut hit_faces: BTreeMap<u32, f64> = BTreeMap::new();
    let r_ceil = radius_px.ceil() as i32;

    // Exact center pixel first
    if ix >= 0 && iy >= 0 && ix < cw as i32 && iy < ch as i32 {
        let id = id_fb.id_buf[(iy as usize) * (cw as usize) + (ix as usize)];
        if id != 0 {
            hit_faces.insert(id, 0.0);
        }
    }
    // Search within tolerance radius for ranked nearby candidates
    for dy in -r_ceil..=r_ceil {
        for dx in -r_ceil..=r_ceil {
            let px = ix + dx;
            let py = iy + dy;
            if px < 0 || py < 0 || px >= cw as i32 || py >= ch as i32 {
                continue;
            }
            let d = ((px as f64 + 0.5 - lx).powi(2) + (py as f64 + 0.5 - ly).powi(2)).sqrt();
            if d <= radius_px {
                let id = id_fb.id_buf[(py as usize) * (cw as usize) + (px as usize)];
                if id != 0 {
                    hit_faces
                        .entry(id)
                        .and_modify(|prev| *prev = prev.min(d))
                        .or_insert(d);
                }
            }
        }
    }

    if hit_faces.is_empty() {
        return Err(format!(
            "no visible geometry hit within {radius_px:.1}px of pixel ({lx:.1}, {ly:.1})"
        ));
    }

    let query_pt = Vec2::new(lx, ly);

    match mode {
        PickMode::Face => {
            let mut cands = Vec::new();
            for (id_val, d) in hit_faces {
                let rec = &scene.face_records[(id_val - 1) as usize];
                if let Some(sub) = asset.submesh(&rec.submesh) {
                    cands.push(make_face_candidate(&sub.evaluated, rec.face_idx, d));
                }
            }
            cands.sort_by(|a, b| a.dist_px.total_cmp(&b.dist_px));
            cands.truncate(8);
            let dsl = format!("faces({})", cands[0].stable_id);
            Ok((cands, Vec::new(), dsl, Some(view.clone())))
        }
        PickMode::Edge | PickMode::Loop | PickMode::Ring => {
            let mut best_edges: BTreeMap<(String, EdgeKey), (f64, String)> = BTreeMap::new();
            for &id_val in hit_faces.keys() {
                let rec = &scene.face_records[(id_val - 1) as usize];
                let Some(sub) = asset.submesh(&rec.submesh) else {
                    continue;
                };
                let mesh = &sub.evaluated;
                let f = &mesh.faces[rec.face_idx];
                let nv = f.verts.len();
                for k in 0..nv {
                    let pa = rec.corners_world[k];
                    let pb = rec.corners_world[(k + 1) % nv];
                    if let (Some((ax, ay, _)), Some((bx, by, _))) = (
                        view.camera.project_world(pa, cw, ch),
                        view.camera.project_world(pb, cw, ch),
                    ) {
                        let (d, _) =
                            point_segment_dist_2d(query_pt, Vec2::new(ax, ay), Vec2::new(bx, by));
                        if d <= radius_px + 2.0 {
                            let ek = mesh.edge_key_from_indices(f.verts[k], f.verts[(k + 1) % nv]);
                            let fref = format!("{}.e{k}", f.id);
                            best_edges
                                .entry((rec.submesh.clone(), ek))
                                .and_modify(|prev| {
                                    if d < prev.0 {
                                        *prev = (d, fref.clone());
                                    }
                                })
                                .or_insert((d, fref));
                        }
                    }
                }
            }
            if best_edges.is_empty() {
                return Err(format!(
                    "no edge found within {radius_px:.1}px of pixel ({lx:.1}, {ly:.1})"
                ));
            }
            let mut cands = Vec::new();
            let mut ranked_keys: Vec<(f64, String, EdgeKey, String)> = best_edges
                .into_iter()
                .map(|((sm, ek), (d, fref))| (d, sm, ek, fref))
                .collect();
            ranked_keys.sort_by(|a, b| a.0.total_cmp(&b.0));

            for (d, sm, ek, fref) in ranked_keys.iter().take(8) {
                if let Some(sub) = asset.submesh(sm) {
                    cands.push(make_edge_candidate(&sub.evaluated, ek, Some(fref.clone()), *d));
                }
            }
            let (_, top_sm, top_ek, top_fref) = &ranked_keys[0];
            let (expanded, dsl) = if let Some(sub) = asset.submesh(top_sm) {
                let mut seed = BTreeSet::new();
                seed.insert(top_ek.clone());
                match mode {
                    PickMode::Loop => (
                        expand_edge_loop(&sub.evaluated, &seed)
                            .iter()
                            .map(EdgeKey::dsl_string)
                            .collect(),
                        format!("edges(loop({top_fref}))"),
                    ),
                    PickMode::Ring => (
                        expand_edge_ring(&sub.evaluated, &seed)
                            .iter()
                            .map(EdgeKey::dsl_string)
                            .collect(),
                        format!("edges(ring({top_fref}))"),
                    ),
                    _ => (Vec::new(), format!("edges({top_fref})")),
                }
            } else {
                (Vec::new(), format!("edges({top_fref})"))
            };
            Ok((cands, expanded, dsl, Some(view.clone())))
        }
        PickMode::Vertex => {
            let mut best_verts: BTreeMap<(String, usize), f64> = BTreeMap::new();
            for &id_val in hit_faces.keys() {
                let rec = &scene.face_records[(id_val - 1) as usize];
                let Some(sub) = asset.submesh(&rec.submesh) else {
                    continue;
                };
                let f = &sub.evaluated.faces[rec.face_idx];
                for (k, &vi) in f.verts.iter().enumerate() {
                    if let Some((vx, vy, _)) = view.camera.project_world(rec.corners_world[k], cw, ch)
                    {
                        let d = query_pt.dist(Vec2::new(vx, vy));
                        if d <= radius_px + 2.0 {
                            best_verts
                                .entry((rec.submesh.clone(), vi))
                                .and_modify(|prev| *prev = prev.min(d))
                                .or_insert(d);
                        }
                    }
                }
            }
            if best_verts.is_empty() {
                return Err(format!(
                    "no vertex found within {radius_px:.1}px of pixel ({lx:.1}, {ly:.1})"
                ));
            }
            let mut cands: Vec<PickCandidate> = best_verts
                .into_iter()
                .filter_map(|((sm, vi), d)| {
                    asset
                        .submesh(&sm)
                        .map(|sub| make_vert_candidate(&sub.evaluated, vi, d))
                })
                .collect();
            cands.sort_by(|a, b| a.dist_px.total_cmp(&b.dist_px));
            cands.truncate(8);
            let dsl = format!("verts({})", cands[0].canonical_id);
            Ok((cands, Vec::new(), dsl, Some(view.clone())))
        }
        PickMode::Through => unreachable!(),
    }
}

#[allow(clippy::type_complexity)]
fn pick_by_region<F>(
    asset: &EvaluatedAsset,
    view: &SidecarView,
    inside_global: F,
    _mode: PickMode,
    only: &[String],
    hide: &[String],
) -> Result<(Vec<PickCandidate>, Vec<String>, String, Option<SidecarView>), String>
where
    F: Fn(f64, f64) -> bool,
{
    let cw = view.viewport[2];
    let ch = view.viewport[3];
    let ox = view.viewport[0] as f64;
    let oy = view.viewport[1] as f64;
    let scene = build_scene_data(asset, DisplayMode::Shaded, only, hide, &[], None, None);
    let mut id_fb = Framebuffer::new(cw, ch, [0, 0, 0, 255]);
    let vp = view.camera.view_proj(cw, ch);
    for tri in &scene.tris {
        rasterize_triangle(&mut id_fb, tri, &vp, true, false, true, |_, _, _, _| [0; 4]);
    }

    let mut hit_ids = BTreeSet::new();
    for y in 0..ch {
        for x in 0..cw {
            if inside_global(ox + x as f64 + 0.5, oy + y as f64 + 0.5) {
                let id = id_fb.id_buf[(y as usize) * (cw as usize) + (x as usize)];
                if id != 0 {
                    hit_ids.insert(id);
                }
            }
        }
    }
    if hit_ids.is_empty() {
        return Err("region selection matched zero visible faces".to_string());
    }
    let mut cands = Vec::new();
    for id_val in hit_ids {
        let rec = &scene.face_records[(id_val - 1) as usize];
        if let Some(sub) = asset.submesh(&rec.submesh) {
            cands.push(make_face_candidate(&sub.evaluated, rec.face_idx, 0.0));
        }
    }
    let ids: Vec<String> = cands.iter().map(|c| c.stable_id.clone()).collect();
    let dsl = format!("faces([{}])", ids.join(", "));
    Ok((cands, Vec::new(), dsl, Some(view.clone())))
}

#[allow(clippy::type_complexity)]
fn pick_by_ray(
    asset: &EvaluatedAsset,
    ray: Ray,
    mode: PickMode,
    only: &[String],
    hide: &[String],
) -> Result<(Vec<PickCandidate>, Vec<String>, String, Option<SidecarView>), String> {
    let only_set: BTreeSet<&str> = only.iter().map(|s| s.as_str()).collect();
    let hide_set: BTreeSet<&str> = hide.iter().map(|s| s.as_str()).collect();

    let mut hits: Vec<(f64, String, usize, Vec3)> = Vec::new();
    for sub in &asset.submeshes {
        if (!only_set.is_empty() && !only_set.contains(sub.name.as_str()))
            || hide_set.contains(sub.name.as_str())
        {
            continue;
        }
        let m = &sub.evaluated;
        for fi in 0..m.faces.len() {
            let f = &m.faces[fi];
            for tri in triangulate_face_corners(m, fi) {
                let a = m.verts[f.verts[tri[0]]].pos;
                let b = m.verts[f.verts[tri[1]]].pos;
                let c = m.verts[f.verts[tri[2]]].pos;
                if let Some((t, _, _)) = ray.intersect_triangle(a, b, c) {
                    hits.push((t, sub.name.clone(), fi, ray.at(t)));
                    break;
                }
            }
        }
    }

    if hits.is_empty() {
        return Err("3D ray did not intersect any geometry".to_string());
    }
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    if mode != PickMode::Through {
        hits.truncate(1);
    }

    let mut cands = Vec::new();
    for (t, sm, fi, hit_p) in hits {
        let sub = asset.submesh(&sm).unwrap();
        let m = &sub.evaluated;
        match mode {
            PickMode::Vertex => {
                let best_v = *m.faces[fi]
                    .verts
                    .iter()
                    .min_by(|&&a, &&b| {
                        m.verts[a]
                            .pos
                            .dist_sq(hit_p)
                            .total_cmp(&m.verts[b].pos.dist_sq(hit_p))
                    })
                    .unwrap();
                cands.push(make_vert_candidate(m, best_v, t));
            }
            PickMode::Edge | PickMode::Loop | PickMode::Ring => {
                let f = &m.faces[fi];
                let nv = f.verts.len();
                let mut best_k = 0usize;
                let mut best_d = f64::INFINITY;
                for k in 0..nv {
                    let a = m.verts[f.verts[k]].pos;
                    let b = m.verts[f.verts[(k + 1) % nv]].pos;
                    let ab = b - a;
                    let l2 = ab.len_sq().max(1e-12);
                    let u = ((hit_p - a).dot(ab) / l2).clamp(0.0, 1.0);
                    let d = hit_p.dist(a + ab * u);
                    if d < best_d {
                        best_d = d;
                        best_k = k;
                    }
                }
                let ek = m.edge_key_from_indices(f.verts[best_k], f.verts[(best_k + 1) % nv]);
                cands.push(make_edge_candidate(m, &ek, Some(format!("{}.e{best_k}", f.id)), best_d));
            }
            PickMode::Face | PickMode::Through => {
                cands.push(make_face_candidate(m, fi, t));
            }
        }
    }
    let dsl = match mode {
        PickMode::Vertex => format!("verts({})", cands[0].canonical_id),
        PickMode::Edge => format!("edges({})", cands[0].stable_id),
        PickMode::Loop => format!("edges(loop({}))", cands[0].stable_id),
        PickMode::Ring => format!("edges(ring({}))", cands[0].stable_id),
        PickMode::Face => format!("faces({})", cands[0].stable_id),
        PickMode::Through => {
            let list: Vec<String> = cands.iter().map(|c| c.stable_id.clone()).collect();
            format!("faces([{}])", list.join(", "))
        }
    };
    Ok((cands, Vec::new(), dsl, None))
}

fn make_face_candidate(mesh: &PolyMesh, fi: usize, dist_px: f64) -> PickCandidate {
    let f = &mesh.faces[fi];
    let groups: Vec<String> = mesh
        .groups
        .iter()
        .filter(|(_, g)| g.faces.contains(&f.id))
        .map(|(k, _)| k.clone())
        .collect();
    PickCandidate {
        kind: "face".to_string(),
        stable_id: f.id.clone(),
        canonical_id: f.id.clone(),
        submesh: mesh.name.clone(),
        created_by_op: f.origin.op_id.clone(),
        world_pos: mesh.face_centroid(fi),
        normal: mesh.face_normal(fi),
        dist_px,
        matching_groups: groups,
    }
}

fn make_edge_candidate(
    mesh: &PolyMesh,
    ek: &EdgeKey,
    face_edge_ref: Option<String>,
    dist_px: f64,
) -> PickCandidate {
    let a = mesh.verts[mesh.vert_index[&ek.a]].pos;
    let b = mesh.verts[mesh.vert_index[&ek.b]].pos;
    let adj = mesh.edge_adjacency();
    let mut n = Vec3::ZERO;
    let mut origin = None;
    if let Some(inc) = adj.get(ek) {
        for &(fi, _, _, _) in inc {
            n += mesh.face_normal(fi);
            if origin.is_none() {
                origin = mesh.faces[fi].origin.op_id.clone();
            }
        }
    }
    let groups: Vec<String> = mesh
        .groups
        .iter()
        .filter(|(_, g)| g.edges.contains(ek))
        .map(|(k, _)| k.clone())
        .collect();
    PickCandidate {
        kind: "edge".to_string(),
        stable_id: face_edge_ref.unwrap_or_else(|| ek.dsl_string()),
        canonical_id: ek.dsl_string(),
        submesh: mesh.name.clone(),
        created_by_op: origin,
        world_pos: (a + b) * 0.5,
        normal: n.try_normalized().unwrap_or(Vec3::Y),
        dist_px,
        matching_groups: groups,
    }
}

fn make_vert_candidate(mesh: &PolyMesh, vi: usize, dist_px: f64) -> PickCandidate {
    let v = &mesh.verts[vi];
    let v2f = mesh.vert_to_faces();
    let mut n = Vec3::ZERO;
    for &fi in &v2f[vi] {
        n += mesh.face_normal(fi);
    }
    let groups: Vec<String> = mesh
        .groups
        .iter()
        .filter(|(_, g)| g.verts.contains(&v.id))
        .map(|(k, _)| k.clone())
        .collect();
    PickCandidate {
        kind: "vertex".to_string(),
        stable_id: v.id.clone(),
        canonical_id: v.id.clone(),
        submesh: mesh.name.clone(),
        created_by_op: v.origin.op_id.clone(),
        world_pos: v.pos,
        normal: n.try_normalized().unwrap_or(Vec3::Y),
        dist_px,
        matching_groups: groups,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_confirm_image(
    asset: &EvaluatedAsset,
    cam: &Camera,
    w: u32,
    h: u32,
    cands: &[PickCandidate],
    expanded_edges: &[String],
    only: &[String],
    hide: &[String],
    out_path: &Path,
) -> Result<(), String> {
    let opts = RenderOptions {
        width: w,
        height: h,
        mode: DisplayMode::ShadedWireframe,
        only: only.to_vec(),
        hide: hide.to_vec(),
        ssaa: 1,
        ..Default::default()
    };
    let scene = build_scene_data(asset, opts.mode, only, hide, &[], None, None);
    let (mut img, _, _) = render_single_view(asset, &scene, cam, "confirm", w, h, [0, 0], &opts);
    let vp = cam.view_proj(w, h);
    let mut fb = Framebuffer::new(w, h, [0, 0, 0, 0]);
    fb.color = img;

    // Highlight primary selected candidate + expanded edges
    if let Some(primary) = cands.first()
        && let Some(sub) = asset.submesh(&primary.submesh)
    {
        let m = &sub.evaluated;
        if primary.kind == "face"
            && let Some(&fi) = m.face_index.get(&primary.stable_id)
        {
            for (a, b, _) in m.face_edges(fi) {
                draw_line_3d(
                    &mut fb,
                    m.verts[a].pos,
                    m.verts[b].pos,
                    &vp,
                    [255, 110, 20, 255],
                    false,
                    0.0,
                    3,
                );
            }
        } else if primary.kind == "edge"
            && let Some(ek) = parse_canonical_edge(&primary.canonical_id)
            && let (Some(&a), Some(&b)) = (m.vert_index.get(&ek.a), m.vert_index.get(&ek.b))
        {
            draw_line_3d(
                &mut fb,
                m.verts[a].pos,
                m.verts[b].pos,
                &vp,
                [40, 245, 255, 255],
                false,
                0.0,
                3,
            );
        }
        for es in expanded_edges {
            if let Some(ek) = parse_canonical_edge(es)
                && let (Some(&a), Some(&b)) = (m.vert_index.get(&ek.a), m.vert_index.get(&ek.b))
            {
                draw_line_3d(
                    &mut fb,
                    m.verts[a].pos,
                    m.verts[b].pos,
                    &vp,
                    [255, 220, 40, 255],
                    false,
                    0.0,
                    2,
                );
            }
        }
    }

    img = fb.color;
    if let Some(primary) = cands.first()
        && let Some((px, py, _)) = cam.project_world(primary.world_pos, w, h)
    {
        let cx = px.round() as i32;
        let cy = py.round() as i32;
        img.fill_rect(cx - 4, cy - 4, 9, 9, [255, 90, 20, 255]);
        draw_line_2d(&mut img, px, py, px + 18.0, py - 18.0, [255, 255, 255, 230], 1);
        draw_badge(
            &mut img,
            cx + 22,
            cy - 22,
            &primary.stable_id,
            1,
            [20, 24, 34, 240],
            [80, 250, 255, 255],
        );
    }

    img.save_png(out_path)
}

fn parse_canonical_edge(s: &str) -> Option<EdgeKey> {
    let inner = s.strip_prefix("edge(")?.strip_suffix(')')?;
    let (a, b) = inner.split_once(',')?;
    Some(EdgeKey::new(a.trim(), b.trim()))
}

fn point_in_polygon(px: f64, py: f64, poly: &[[f64; 2]]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let xi = poly[i][0];
        let yi = poly[i][1];
        let xj = poly[j][0];
        let yj = poly[j][1];
        if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}
