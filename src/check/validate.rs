//! Complete mesh validation engine running on both cage and evaluated meshes (§5.2).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::check::{CheckReport, Diagnostic, FidelityTier, Severity};
use crate::dsl::{NormalMode, TopologyIntent};
use crate::math::{Aabb, EPS, Plane, Vec3};
use crate::mesh::normals::build_render_mesh;
use crate::mesh::triangulate::triangulate_face_corners;
use crate::mesh::{EdgeKey, PolyMesh};
use crate::ops::{EvaluatedAsset, EvaluatedSubmesh};

#[derive(Debug, Clone)]
pub struct CheckConfig {
    pub tier: FidelityTier,
    pub coincident_tol: f64,
    pub t_junction_tol: f64,
    pub non_planar_deg: f64,
    pub sliver_min_angle_deg: f64,
    pub shading_deviation_deg: f64,
    pub faceting_deg_override: Option<f64>,
    pub check_self_intersections: bool,
}

impl Default for CheckConfig {
    fn default() -> Self {
        Self {
            tier: FidelityTier::Production,
            coincident_tol: 1e-4,
            t_junction_tol: 1e-4,
            non_planar_deg: 5.0,
            sliver_min_angle_deg: 5.0,
            shading_deviation_deg: 12.0,
            faceting_deg_override: None,
            check_self_intersections: true,
        }
    }
}

pub fn check_asset(asset: &EvaluatedAsset, cfg: &CheckConfig) -> CheckReport {
    let mut diags = Vec::new();
    for sub in &asset.submeshes {
        if sub.has_subdivide {
            validate_mesh(&sub.cage, sub, "cage", true, cfg, &mut diags);
            validate_mesh(&sub.evaluated, sub, "evaluated", false, cfg, &mut diags);
        } else {
            validate_mesh(&sub.evaluated, sub, "evaluated", false, cfg, &mut diags);
        }
    }
    CheckReport { diagnostics: diags }
}

fn validate_mesh(
    mesh: &PolyMesh,
    sub: &EvaluatedSubmesh,
    stage: &str,
    is_subdiv_cage: bool,
    cfg: &CheckConfig,
    diags: &mut Vec<Diagnostic>,
) {
    let adj = mesh.edge_adjacency();
    let v2f = mesh.vert_to_faces();

    // ------------------------------------------------------------------------
    // ERRORS
    // ------------------------------------------------------------------------

    // 1. Degenerate faces & Self-folding quads & Duplicate faces
    let mut seen_face_sets: BTreeMap<Vec<usize>, String> = BTreeMap::new();
    for (fi, f) in mesh.faces.iter().enumerate() {
        let unique: BTreeSet<usize> = f.verts.iter().copied().collect();
        let area = mesh.face_area(fi);
        if unique.len() != f.verts.len() || area < 1e-10 || !area.is_finite() {
            diags.push(Diagnostic {
                severity: Severity::Error,
                code: "E015".to_string(),
                slug: "degenerate_face".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: vec![f.id.clone()],
                op_id: f.origin.op_id.clone(),
                span: Some(f.origin.span.clone()),
                message: format!(
                    "face '{}' is degenerate (area {:.3e} m², {} unique verts of {})",
                    f.id,
                    area,
                    unique.len(),
                    f.verts.len()
                ),
                hint: "check for collapsed vertices, zero-distance extrudes, or collinear corners"
                    .to_string(),
            });
            continue;
        }

        // Duplicate face check (same sorted vertex set)
        let mut key: Vec<usize> = f.verts.clone();
        key.sort_unstable();
        if let Some(prev_fid) = seen_face_sets.get(&key) {
            diags.push(Diagnostic {
                severity: Severity::Error,
                code: "E016".to_string(),
                slug: "duplicate_face".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: vec![prev_fid.clone(), f.id.clone()],
                op_id: f.origin.op_id.clone(),
                span: Some(f.origin.span.clone()),
                message: format!(
                    "face '{}' duplicates the exact vertex set of face '{}'",
                    f.id, prev_fid
                ),
                hint: "remove the duplicate face or check mirror/bridge overlap".to_string(),
            });
        } else {
            seen_face_sets.insert(key, f.id.clone());
        }

        // Self-folding / bowtie quad check
        if f.verts.len() == 4 {
            let p0 = mesh.verts[f.verts[0]].pos;
            let p1 = mesh.verts[f.verts[1]].pos;
            let p2 = mesh.verts[f.verts[2]].pos;
            let p3 = mesh.verts[f.verts[3]].pos;

            let n0 = (p1 - p0).cross(p2 - p0).try_normalized();
            let n1 = (p2 - p0).cross(p3 - p0).try_normalized();
            let n2 = (p1 - p0).cross(p3 - p0).try_normalized();
            let n3 = (p2 - p1).cross(p3 - p1).try_normalized();

            let split_a_folds = match (n0, n1) {
                (Some(a), Some(b)) => a.dot(b) < -0.2,
                _ => true,
            };
            let split_b_folds = match (n2, n3) {
                (Some(a), Some(b)) => a.dot(b) < -0.2,
                _ => true,
            };
            if split_a_folds && split_b_folds {
                diags.push(Diagnostic {
                    severity: Severity::Error,
                    code: "E017".to_string(),
                    slug: "self_folding_quad".to_string(),
                    stage: stage.to_string(),
                    submesh: mesh.name.clone(),
                    elements: vec![f.id.clone()],
                    op_id: f.origin.op_id.clone(),
                    span: Some(f.origin.span.clone()),
                    message: format!(
                        "quad '{}' is self-folding / bowtie (both diagonal triangulations invert)",
                        f.id
                    ),
                    hint: "verify CCW vertex order or reduce the transform / inset / bevel offset"
                        .to_string(),
                });
            }
        }
    }

    // 2. Non-manifold edges & Inconsistent winding
    let mut boundary_edges: BTreeSet<EdgeKey> = BTreeSet::new();
    let mut non_manifold_edges = Vec::new();
    let mut bad_winding_edges = Vec::new();

    for (ek, inc) in &adj {
        if inc.len() == 1 {
            boundary_edges.insert(ek.clone());
        } else if inc.len() > 2 {
            non_manifold_edges.push((ek.clone(), inc.len(), inc[0].0));
        } else if inc.len() == 2 {
            // Consistent manifold winding requires the two faces to traverse the shared edge in OPPOSITE directions
            let (f0, _, a0, b0) = inc[0];
            let (f1, _, a1, b1) = inc[1];
            if a0 == a1 && b0 == b1 {
                bad_winding_edges.push((ek.clone(), f0, f1));
            }
        }
    }

    for (ek, count, fi) in non_manifold_edges {
        diags.push(Diagnostic {
            severity: Severity::Error,
            code: "E001".to_string(),
            slug: "non_manifold_edge".to_string(),
            stage: stage.to_string(),
            submesh: mesh.name.clone(),
            elements: vec![ek.dsl_string()],
            op_id: mesh.faces[fi].origin.op_id.clone(),
            span: Some(mesh.faces[fi].origin.span.clone()),
            message: format!("edge {ek} is shared by {count} faces (manifold requires <= 2)"),
            hint: "remove internal interior faces or separate intersecting shells into submeshes"
                .to_string(),
        });
    }

    for (ek, f0, f1) in bad_winding_edges {
        diags.push(Diagnostic {
            severity: Severity::Error,
            code: "E013".to_string(),
            slug: "inconsistent_winding".to_string(),
            stage: stage.to_string(),
            submesh: mesh.name.clone(),
            elements: vec![
                ek.dsl_string(),
                mesh.faces[f0].id.clone(),
                mesh.faces[f1].id.clone(),
            ],
            op_id: mesh.faces[f1].origin.op_id.clone(),
            span: Some(mesh.faces[f1].origin.span.clone()),
            message: format!(
                "faces '{}' and '{}' have opposing winding across edge {ek}",
                mesh.faces[f0].id, mesh.faces[f1].id
            ),
            hint: "reverse the vertex order of the inverted face so all front faces are CCW from outside"
                .to_string(),
        });
    }

    // 3. Non-manifold vertices (pinch vertices where incident faces form > 1 umbrella/fan)
    for (vi, inc_faces) in v2f.iter().enumerate() {
        if inc_faces.len() < 2 {
            continue;
        }
        let mut f_adj: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &fi in inc_faces {
            f_adj.entry(fi).or_default();
        }
        for &fi in inc_faces {
            for (ea, eb, ek) in mesh.face_edges(fi) {
                if (ea == vi || eb == vi)
                    && let Some(einc) = adj.get(&ek)
                {
                    for &(ofi, _, _, _) in einc {
                        if ofi != fi && f_adj.contains_key(&ofi) {
                            f_adj.entry(fi).or_default().push(ofi);
                        }
                    }
                }
            }
        }
        let mut visited = BTreeSet::new();
        let mut q = VecDeque::new();
        let start = inc_faces[0];
        visited.insert(start);
        q.push_back(start);
        while let Some(cur) = q.pop_front() {
            if let Some(ns) = f_adj.get(&cur) {
                for &nf in ns {
                    if visited.insert(nf) {
                        q.push_back(nf);
                    }
                }
            }
        }
        if visited.len() != inc_faces.len() {
            diags.push(Diagnostic {
                severity: Severity::Error,
                code: "E002".to_string(),
                slug: "non_manifold_vertex".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: vec![mesh.verts[vi].id.clone()],
                op_id: mesh.verts[vi].origin.op_id.clone(),
                span: Some(mesh.verts[vi].origin.span.clone()),
                message: format!(
                    "vertex '{}' is non-manifold (pinch vertex joining disconnected face fans)",
                    mesh.verts[vi].id
                ),
                hint: "split the pinched vertex or add connecting geometry between the shells"
                    .to_string(),
            });
        }
    }

    // 4. Boundary loops (error on `closed` submeshes, or unexpected boundaries on `open` submeshes)
    let loops = trace_boundary_loops(mesh, &boundary_edges);
    match mesh.topology {
        TopologyIntent::Closed => {
            for (li, bloop) in loops.iter().enumerate() {
                let first_edge = &bloop[0];
                let fi = adj[first_edge][0].0;
                diags.push(Diagnostic {
                    severity: Severity::Error,
                    code: "E012".to_string(),
                    slug: "boundary_edge".to_string(),
                    stage: stage.to_string(),
                    submesh: mesh.name.clone(),
                    elements: bloop.iter().map(EdgeKey::dsl_string).collect(),
                    op_id: mesh.faces[fi].origin.op_id.clone(),
                    span: Some(mesh.faces[fi].origin.span.clone()),
                    message: format!(
                        "closed submesh has open boundary loop #{li} ({} edges)",
                        bloop.len()
                    ),
                    hint: "cap the hole, mirror across the open seam, or declare `topology open`"
                        .to_string(),
                });
            }
        }
        TopologyIntent::Open => {
            if let Some(expected) = sub.allow_boundary_loops
                && loops.len() > expected
            {
                diags.push(Diagnostic {
                    severity: Severity::Error,
                    code: "E012".to_string(),
                    slug: "boundary_edge".to_string(),
                    stage: stage.to_string(),
                    submesh: mesh.name.clone(),
                    elements: boundary_edges.iter().map(EdgeKey::dsl_string).collect(),
                    op_id: None,
                    span: None,
                    message: format!(
                        "open submesh has {} boundary loop(s), exceeding `allow_boundary_loops {expected}`",
                        loops.len()
                    ),
                    hint: "close unintended holes or update `allow_boundary_loops`".to_string(),
                });
            }
            if let Some(ref allowed) = sub.allow_boundary_edges {
                let unexpected: Vec<EdgeKey> = boundary_edges
                    .iter()
                    .filter(|e| !allowed.contains(*e))
                    .cloned()
                    .collect();
                if !unexpected.is_empty() {
                    diags.push(Diagnostic {
                        severity: Severity::Error,
                        code: "E012".to_string(),
                        slug: "boundary_edge".to_string(),
                        stage: stage.to_string(),
                        submesh: mesh.name.clone(),
                        elements: unexpected.iter().map(EdgeKey::dsl_string).collect(),
                        op_id: None,
                        span: None,
                        message: format!(
                            "open submesh has {} boundary edge(s) outside `allow_boundary`",
                            unexpected.len()
                        ),
                        hint: "close the unintended boundary or include it in `allow_boundary`"
                            .to_string(),
                    });
                }
            }
        }
    }

    // 5. Inverted closed submesh (negative signed volume)
    if matches!(mesh.topology, TopologyIntent::Closed) && boundary_edges.is_empty() && !mesh.faces.is_empty() {
        let vol = signed_volume(mesh);
        if vol < -1e-9 {
            diags.push(Diagnostic {
                severity: Severity::Error,
                code: "E014".to_string(),
                slug: "inverted_volume".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: vec![mesh.name.clone()],
                op_id: None,
                span: None,
                message: format!(
                    "closed submesh '{}' is inside-out (signed volume = {vol:.6} m³)",
                    mesh.name
                ),
                hint: "reverse face vertex order so all faces wind CCW when viewed from outside"
                    .to_string(),
            });
        }
    }

    // ------------------------------------------------------------------------
    // WARNINGS (configurable thresholds)
    // ------------------------------------------------------------------------

    // W005: Unused vertices
    let unused: Vec<usize> = (0..mesh.verts.len())
        .filter(|&vi| v2f[vi].is_empty())
        .collect();
    if !unused.is_empty() {
        diags.push(Diagnostic {
            severity: Severity::Warning,
            code: "W005".to_string(),
            slug: "unused_vertex".to_string(),
            stage: stage.to_string(),
            submesh: mesh.name.clone(),
            elements: unused.iter().map(|&vi| mesh.verts[vi].id.clone()).collect(),
            op_id: mesh.verts[unused[0]].origin.op_id.clone(),
            span: Some(mesh.verts[unused[0]].origin.span.clone()),
            message: format!("{} vertex(es) are not referenced by any face", unused.len()),
            hint: "remove unused vertices or connect them into faces".to_string(),
        });
    }

    // W001: Coincident unwelded vertices (spatial hash grid for O(N) performance)
    let mut coincident_pairs = Vec::new();
    let tol = cfg.coincident_tol;
    if tol > 0.0 && mesh.verts.len() > 1 {
        let inv = 1.0 / tol;
        let mut grid: BTreeMap<(i64, i64, i64), Vec<usize>> = BTreeMap::new();
        for (vi, v) in mesh.verts.iter().enumerate() {
            let cx = (v.pos.x * inv).floor() as i64;
            let cy = (v.pos.y * inv).floor() as i64;
            let cz = (v.pos.z * inv).floor() as i64;
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(bucket) = grid.get(&(cx + dx, cy + dy, cz + dz)) {
                            for &other in bucket {
                                if v.pos.dist(mesh.verts[other].pos) <= tol {
                                    coincident_pairs.push((other, vi));
                                }
                            }
                        }
                    }
                }
            }
            grid.entry((cx, cy, cz)).or_default().push(vi);
        }
    }
    if !coincident_pairs.is_empty() {
        diags.push(Diagnostic {
            severity: Severity::Warning,
            code: "W001".to_string(),
            slug: "coincident_vertices".to_string(),
            stage: stage.to_string(),
            submesh: mesh.name.clone(),
            elements: coincident_pairs
                .iter()
                .take(8)
                .map(|&(a, b)| format!("{}~{}", mesh.verts[a].id, mesh.verts[b].id))
                .collect(),
            op_id: None,
            span: None,
            message: format!(
                "{} pair(s) of distinct vertices are within {:.1e} m",
                coincident_pairs.len(),
                tol
            ),
            hint: "run `weld verts(all) distance=...` if these vertices should be merged"
                .to_string(),
        });
    }

    // W002: T-junctions (boundary vertex lying on the interior of another edge)
    if cfg.t_junction_tol > 0.0 && !boundary_edges.is_empty() {
        let mut bverts = BTreeSet::new();
        for ek in &boundary_edges {
            bverts.insert(mesh.vert_index[&ek.a]);
            bverts.insert(mesh.vert_index[&ek.b]);
        }
        let mut tjuncs = Vec::new();
        for &vi in &bverts {
            let p = mesh.verts[vi].pos;
            for ek in &boundary_edges {
                let a = mesh.vert_index[&ek.a];
                let b = mesh.vert_index[&ek.b];
                if vi == a || vi == b {
                    continue;
                }
                let pa = mesh.verts[a].pos;
                let pb = mesh.verts[b].pos;
                let ab = pb - pa;
                let len2 = ab.len_sq();
                if len2 < EPS {
                    continue;
                }
                let t = (p - pa).dot(ab) / len2;
                if t > 0.01 && t < 0.99 {
                    let proj = pa + ab * t;
                    if p.dist(proj) <= cfg.t_junction_tol {
                        tjuncs.push(format!("{} on {}", mesh.verts[vi].id, ek));
                    }
                }
            }
        }
        if !tjuncs.is_empty() {
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "W002".to_string(),
                slug: "t_junction".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: tjuncs.clone(),
                op_id: None,
                span: None,
                message: format!("detected {} T-junction(s) on boundary edges", tjuncs.len()),
                hint: "split the opposing edge or add a matching loop cut so vertices connect cleanly"
                    .to_string(),
            });
        }
    }

    // W003: Non-planar quads & W004: Sliver faces
    let mut non_planar_faces = Vec::new();
    let mut sliver_faces = Vec::new();
    for (fi, f) in mesh.faces.iter().enumerate() {
        if f.verts.len() == 4 {
            let p0 = mesh.verts[f.verts[0]].pos;
            let p1 = mesh.verts[f.verts[1]].pos;
            let p2 = mesh.verts[f.verts[2]].pos;
            let p3 = mesh.verts[f.verts[3]].pos;
            let n0 = (p1 - p0).cross(p2 - p0).try_normalized();
            let n1 = (p2 - p0).cross(p3 - p0).try_normalized();
            if let (Some(a), Some(b)) = (n0, n1) {
                let deg = a.angle_between(b).to_degrees();
                if deg > cfg.non_planar_deg {
                    non_planar_faces.push((f.id.clone(), deg, fi));
                }
            }
        }
        // Check minimum interior angle of triangulated sub-triangles for slivers
        let mut min_ang_deg = 180.0f64;
        for tri in triangulate_face_corners(mesh, fi) {
            let a = mesh.verts[f.verts[tri[0]]].pos;
            let b = mesh.verts[f.verts[tri[1]]].pos;
            let c = mesh.verts[f.verts[tri[2]]].pos;
            let ang0 = (b - a).angle_between(c - a).to_degrees();
            let ang1 = (a - b).angle_between(c - b).to_degrees();
            let ang2 = (a - c).angle_between(b - c).to_degrees();
            min_ang_deg = min_ang_deg.min(ang0).min(ang1).min(ang2);
        }
        if min_ang_deg < cfg.sliver_min_angle_deg && mesh.face_area(fi) >= 1e-10 {
            sliver_faces.push((f.id.clone(), min_ang_deg, fi));
        }
    }
    if !non_planar_faces.is_empty() {
        let worst = non_planar_faces
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        diags.push(Diagnostic {
            severity: Severity::Warning,
            code: "W003".to_string(),
            slug: "non_planar_quad".to_string(),
            stage: stage.to_string(),
            submesh: mesh.name.clone(),
            elements: non_planar_faces.iter().map(|x| x.0.clone()).collect(),
            op_id: mesh.faces[worst.2].origin.op_id.clone(),
            span: Some(mesh.faces[worst.2].origin.span.clone()),
            message: format!(
                "{} non-planar quad(s) exceed {:.1}° bend (worst: '{}' at {:.1}°)",
                non_planar_faces.len(),
                cfg.non_planar_deg,
                worst.0,
                worst.1
            ),
            hint: "use `align faces(...) plane=best_fit` to flatten or add a supporting loop cut"
                .to_string(),
        });
    }
    if !sliver_faces.is_empty() {
        let worst = sliver_faces
            .iter()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        diags.push(Diagnostic {
            severity: Severity::Warning,
            code: "W004".to_string(),
            slug: "sliver_face".to_string(),
            stage: stage.to_string(),
            submesh: mesh.name.clone(),
            elements: sliver_faces.iter().map(|x| x.0.clone()).collect(),
            op_id: mesh.faces[worst.2].origin.op_id.clone(),
            span: Some(mesh.faces[worst.2].origin.span.clone()),
            message: format!(
                "{} sliver face(s) with corner angle < {:.1}° (worst: '{}' at {:.2}°)",
                sliver_faces.len(),
                cfg.sliver_min_angle_deg,
                worst.0,
                worst.1
            ),
            hint: "adjust vertex spacing or weld nearly-collinear vertices".to_string(),
        });
    }

    // W031: Faceting (evaluated mesh only)
    let faceting_limit = cfg
        .faceting_deg_override
        .or(cfg.tier.spec().max_faceting_deg);
    if !is_subdiv_cage
        && !matches!(mesh.shading.normals, NormalMode::Flat)
        && let Some(max_deg) = faceting_limit
    {
        let mut faceted_edges = Vec::new();
        let mut worst_deg = 0.0f64;
        for (ek, inc) in &adj {
            if inc.len() != 2 || mesh.is_edge_hard(ek, &adj) {
                continue;
            }
            if let Some(ang) = mesh.edge_dihedral_angle(ek, &adj) {
                let deg = ang.to_degrees();
                if deg > max_deg {
                    faceted_edges.push(ek.dsl_string());
                    worst_deg = worst_deg.max(deg);
                }
            }
        }
        if !faceted_edges.is_empty() {
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "W031".to_string(),
                slug: "faceting".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: faceted_edges.clone(),
                op_id: None,
                span: None,
                message: format!(
                    "{} smooth-shaded edge(s) exceed {} tier faceting limit of {:.1}° (worst: {:.1}°)",
                    faceted_edges.len(),
                    cfg.tier.spec().name,
                    max_deg,
                    worst_deg
                ),
                hint: "add more segments / loop cuts / bevels, mark intentional hard edges, or subdivide"
                    .to_string(),
            });
        }
    }

    // W032: Razor-sharp edges (evaluated mesh only, production/high tier)
    if !is_subdiv_cage && cfg.tier.spec().warn_razor_sharp {
        let mut razor = Vec::new();
        for (ek, inc) in &adj {
            if inc.len() != 2 {
                continue;
            }
            let is_hard = mesh.is_edge_hard(ek, &adj);
            let crease = mesh.edge_creases.get(ek).copied().unwrap_or(0.0);
            if is_hard
                && crease <= 0.0
                && let Some(ang) = mesh.edge_dihedral_angle(ek, &adj)
                && ang.to_degrees() > 45.0
            {
                // Check that neither adjacent face is a thin bevel strip
                let a0 = mesh.face_area(inc[0].0);
                let a1 = mesh.face_area(inc[1].0);
                let len = mesh.verts[mesh.vert_index[&ek.a]]
                    .pos
                    .dist(mesh.verts[mesh.vert_index[&ek.b]].pos)
                    .max(EPS);
                let w0 = a0 / len;
                let w1 = a1 / len;
                if w0 > 0.015 && w1 > 0.015 {
                    razor.push(ek.dsl_string());
                }
            }
        }
        if !razor.is_empty() {
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "W032".to_string(),
                slug: "razor_sharp_edge".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: razor.clone(),
                op_id: None,
                span: None,
                message: format!(
                    "{} razor-sharp hard edge(s) without bevel or crease at `{}` tier",
                    razor.len(),
                    cfg.tier.spec().name
                ),
                hint: "bevel hard exterior edges so they catch specular highlights cleanly"
                    .to_string(),
            });
        }
    }

    // W033: Shading artifacts on large planar faces (evaluated mesh only)
    if !is_subdiv_cage && !matches!(mesh.shading.normals, NormalMode::Flat) && !mesh.faces.is_empty()
    {
        let rmesh = build_render_mesh(mesh);
        let avg_area = mesh
            .faces
            .iter()
            .enumerate()
            .map(|(fi, _)| mesh.face_area(fi))
            .sum::<f64>()
            / (mesh.faces.len() as f64);
        let mut artifact_faces = Vec::new();
        let mut worst_dev = 0.0f64;

        for fi in 0..mesh.faces.len() {
            let area = mesh.face_area(fi);
            if area < avg_area * 1.25 {
                continue;
            }
            // Only flag planar faces
            let fn_ = mesh.face_normal(fi);
            let plane = Plane::from_point_normal(mesh.face_centroid(fi), fn_);
            let planar = mesh.faces[fi]
                .verts
                .iter()
                .all(|&vi| plane.signed_distance(mesh.verts[vi].pos).abs() < 1e-4);
            if !planar {
                continue;
            }
            let max_dev = rmesh.face_corner_normals[fi]
                .iter()
                .map(|cn| cn.angle_between(fn_).to_degrees())
                .fold(0.0f64, f64::max);
            if max_dev > cfg.shading_deviation_deg {
                artifact_faces.push(mesh.faces[fi].id.clone());
                worst_dev = worst_dev.max(max_dev);
            }
        }
        if !artifact_faces.is_empty() {
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "W033".to_string(),
                slug: "shading_artifact".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: artifact_faces.clone(),
                op_id: None,
                span: None,
                message: format!(
                    "{} large planar face(s) have vertex normals deviating up to {:.1}° from the face normal",
                    artifact_faces.len(),
                    worst_dev
                ),
                hint: "enable `normals weighted` and set `face_strength strong` on flat panels / `weak` on bevels, or add support loops"
                    .to_string(),
            });
        }
    }

    // W034 & W035: Subdivision cage checks (triangles/poles on curved regions & unsupported creases)
    if is_subdiv_cage {
        let mut curved_tris = Vec::new();
        for (fi, f) in mesh.faces.iter().enumerate() {
            if f.verts.len() == 3 {
                // Check if adjacent faces bend (curved region)
                let fn_ = mesh.face_normal(fi);
                let mut bends = false;
                for (_, _, ek) in mesh.face_edges(fi) {
                    if let Some(inc) = adj.get(&ek) {
                        for &(ofi, _, _, _) in inc {
                            if ofi != fi && mesh.face_normal(ofi).angle_between(fn_).to_degrees() > 10.0 {
                                bends = true;
                            }
                        }
                    }
                }
                if bends {
                    curved_tris.push(f.id.clone());
                }
            }
        }
        let vn = mesh.vert_neighbors();
        let mut curved_poles = Vec::new();
        for (vi, nbrs) in vn.iter().enumerate() {
            let val = nbrs.len();
            if val != 4 && val >= 3 && !v2f[vi].is_empty() {
                // Check whether incident faces are non-coplanar (curved region)
                let f0_n = mesh.face_normal(v2f[vi][0]);
                let curved = v2f[vi]
                    .iter()
                    .any(|&fi| mesh.face_normal(fi).angle_between(f0_n).to_degrees() > 15.0);
                // Ignore boundary vertices
                let on_boundary = v2f[vi].iter().any(|&fi| {
                    mesh.face_edges(fi).iter().any(|&(a, b, ref ek)| {
                        (a == vi || b == vi) && adj.get(ek).is_some_and(|v| v.len() == 1)
                    })
                });
                if curved && !on_boundary && (val >= 6 || val == 3) {
                    curved_poles.push(format!("{}(v={val})", mesh.verts[vi].id));
                }
            }
        }
        if !curved_tris.is_empty() || !curved_poles.is_empty() {
            let mut elems = curved_tris.clone();
            elems.extend(curved_poles.clone());
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "W034".to_string(),
                slug: "subdiv_cage_topology".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: elems,
                op_id: None,
                span: None,
                message: format!(
                    "subdivision cage has {} triangle(s) and {} irregular pole(s) in curved regions",
                    curved_tris.len(),
                    curved_poles.len()
                ),
                hint: "prefer all-quad topology with 4-valent vertices on curved surfaces before `subdivide`"
                    .to_string(),
            });
        }

        // W035: Creased edges terminating as darts (valence-1 crease endpoint without support)
        let mut vert_crease_deg: BTreeMap<usize, usize> = BTreeMap::new();
        for (ek, &w) in &mesh.edge_creases {
            if w > 0.0
                && let (Some(&a), Some(&b)) = (mesh.vert_index.get(&ek.a), mesh.vert_index.get(&ek.b))
            {
                *vert_crease_deg.entry(a).or_insert(0) += 1;
                *vert_crease_deg.entry(b).or_insert(0) += 1;
            }
        }
        let darts: Vec<String> = vert_crease_deg
            .into_iter()
            .filter(|&(_, deg)| deg == 1)
            .map(|(vi, _)| mesh.verts[vi].id.clone())
            .collect();
        if !darts.is_empty() {
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "W035".to_string(),
                slug: "subdiv_crease_unsupported".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: darts.clone(),
                op_id: None,
                span: None,
                message: format!(
                    "{} crease(s) terminate abruptly at an unsupported dart vertex",
                    darts.len()
                ),
                hint: "continue the crease around a closed loop or add supporting edge loops"
                    .to_string(),
            });
        }
    }

    // W006: Self-intersection check (BVH over non-adjacent triangles)
    if cfg.check_self_intersections && !is_subdiv_cage && mesh.faces.len() <= 20_000 {
        let hits = find_self_intersections(mesh);
        if !hits.is_empty() {
            diags.push(Diagnostic {
                severity: Severity::Warning,
                code: "W006".to_string(),
                slug: "self_intersection".to_string(),
                stage: stage.to_string(),
                submesh: mesh.name.clone(),
                elements: hits
                    .iter()
                    .take(8)
                    .map(|&(f0, f1)| format!("{}x{}", mesh.faces[f0].id, mesh.faces[f1].id))
                    .collect(),
                op_id: None,
                span: None,
                message: format!("detected {} self-intersecting face pair(s)", hits.len()),
                hint: "inspect overlapping regions and adjust offsets or separate submeshes"
                    .to_string(),
            });
        }
    }
}

/// Trace boundary edges into complete closed (or open) loops.
pub fn trace_boundary_loops(
    mesh: &PolyMesh,
    boundary_edges: &BTreeSet<EdgeKey>,
) -> Vec<Vec<EdgeKey>> {
    let mut adj: BTreeMap<usize, Vec<(usize, EdgeKey)>> = BTreeMap::new();
    for ek in boundary_edges {
        let a = mesh.vert_index[&ek.a];
        let b = mesh.vert_index[&ek.b];
        adj.entry(a).or_default().push((b, ek.clone()));
        adj.entry(b).or_default().push((a, ek.clone()));
    }
    let mut visited_edges: BTreeSet<EdgeKey> = BTreeSet::new();
    let mut loops = Vec::new();

    for ek in boundary_edges {
        if visited_edges.contains(ek) {
            continue;
        }
        let start_v = mesh.vert_index[&ek.a];
        let mut cur_v = mesh.vert_index[&ek.b];
        let mut cur_loop = vec![ek.clone()];
        visited_edges.insert(ek.clone());

        while cur_v != start_v {
            let next = adj
                .get(&cur_v)
                .and_then(|list| list.iter().find(|(_, e)| !visited_edges.contains(e)));
            if let Some((nv, ne)) = next {
                visited_edges.insert(ne.clone());
                cur_loop.push(ne.clone());
                cur_v = *nv;
            } else {
                break;
            }
        }
        loops.push(cur_loop);
    }
    loops
}

pub fn signed_volume(mesh: &PolyMesh) -> f64 {
    let mut vol = 0.0;
    for fi in 0..mesh.faces.len() {
        let f = &mesh.faces[fi];
        for tri in triangulate_face_corners(mesh, fi) {
            let a = mesh.verts[f.verts[tri[0]]].pos;
            let b = mesh.verts[f.verts[tri[1]]].pos;
            let c = mesh.verts[f.verts[tri[2]]].pos;
            vol += a.dot(b.cross(c)) / 6.0;
        }
    }
    vol
}

struct BvhTri {
    face_idx: usize,
    v_ids: [usize; 3],
    pts: [Vec3; 3],
    aabb: Aabb,
}

enum BvhNode {
    Leaf {
        aabb: Aabb,
        start: usize,
        end: usize,
    },
    Branch {
        aabb: Aabb,
        left: Box<BvhNode>,
        right: Box<BvhNode>,
    },
}

impl BvhNode {
    fn aabb(&self) -> Aabb {
        match self {
            BvhNode::Leaf { aabb, .. } | BvhNode::Branch { aabb, .. } => *aabb,
        }
    }
}

fn build_bvh(tris: &mut [BvhTri], start: usize, end: usize) -> BvhNode {
    let mut aabb = Aabb::EMPTY;
    for t in &tris[start..end] {
        aabb = aabb.union(&t.aabb);
    }
    if end - start <= 8 {
        return BvhNode::Leaf { aabb, start, end };
    }
    let sz = aabb.size();
    let axis = if sz.x >= sz.y && sz.x >= sz.z {
        0
    } else if sz.y >= sz.z {
        1
    } else {
        2
    };
    let mid = (start + end) / 2;
    tris[start..end].sort_by(|a, b| {
        a.aabb
            .center()
            .axis(axis)
            .total_cmp(&b.aabb.center().axis(axis))
    });
    let left = Box::new(build_bvh(tris, start, mid));
    let right = Box::new(build_bvh(tris, mid, end));
    BvhNode::Branch { aabb, left, right }
}

fn query_bvh(node: &BvhNode, tris: &[BvhTri], query_idx: usize, out: &mut BTreeSet<(usize, usize)>) {
    let q = &tris[query_idx];
    if !node.aabb().intersects_aabb(&q.aabb) {
        return;
    }
    match node {
        BvhNode::Leaf { start, end, .. } => {
            for (j, o) in tris.iter().enumerate().take(*end).skip(*start) {
                if j <= query_idx {
                    continue;
                }
                if q.face_idx == o.face_idx || !q.aabb.intersects_aabb(&o.aabb) {
                    continue;
                }
                // Skip triangles sharing any vertex
                if q.v_ids.iter().any(|v| o.v_ids.contains(v)) {
                    continue;
                }
                if triangles_intersect_strict(q.pts, o.pts) {
                    let pair = if q.face_idx < o.face_idx {
                        (q.face_idx, o.face_idx)
                    } else {
                        (o.face_idx, q.face_idx)
                    };
                    out.insert(pair);
                }
            }
        }
        BvhNode::Branch { left, right, .. } => {
            query_bvh(left, tris, query_idx, out);
            query_bvh(right, tris, query_idx, out);
        }
    }
}

fn find_self_intersections(mesh: &PolyMesh) -> Vec<(usize, usize)> {
    let mut tris = Vec::new();
    for fi in 0..mesh.faces.len() {
        let f = &mesh.faces[fi];
        for tri in triangulate_face_corners(mesh, fi) {
            let v_ids = [f.verts[tri[0]], f.verts[tri[1]], f.verts[tri[2]]];
            let pts = [
                mesh.verts[v_ids[0]].pos,
                mesh.verts[v_ids[1]].pos,
                mesh.verts[v_ids[2]].pos,
            ];
            let aabb = Aabb::from_points(pts);
            tris.push(BvhTri {
                face_idx: fi,
                v_ids,
                pts,
                aabb,
            });
        }
    }
    if tris.len() < 2 {
        return Vec::new();
    }
    let n_tris = tris.len();
    let root = build_bvh(&mut tris, 0, n_tris);
    let mut pairs = BTreeSet::new();
    for i in 0..tris.len() {
        query_bvh(&root, &tris, i, &mut pairs);
        if pairs.len() >= 64 {
            break;
        }
    }
    pairs.into_iter().collect()
}

/// Strict interior triangle-triangle intersection test (checks if any edge of one pierces the interior of the other).
fn triangles_intersect_strict(t1: [Vec3; 3], t2: [Vec3; 3]) -> bool {
    edge_pierces_tri(t1[0], t1[1], t2)
        || edge_pierces_tri(t1[1], t1[2], t2)
        || edge_pierces_tri(t1[2], t1[0], t2)
        || edge_pierces_tri(t2[0], t2[1], t1)
        || edge_pierces_tri(t2[1], t2[2], t1)
        || edge_pierces_tri(t2[2], t2[0], t1)
}

fn edge_pierces_tri(p0: Vec3, p1: Vec3, tri: [Vec3; 3]) -> bool {
    let dir = p1 - p0;
    let len = dir.len();
    if len < EPS {
        return false;
    }
    let e1 = tri[1] - tri[0];
    let e2 = tri[2] - tri[0];
    let h = dir.cross(e2);
    let det = e1.dot(h);
    if det.abs() < 1e-11 {
        return false;
    }
    let inv = 1.0 / det;
    let s = p0 - tri[0];
    let u = inv * s.dot(h);
    if u <= 1e-5 || u >= 1.0 - 1e-5 {
        return false;
    }
    let q = s.cross(e1);
    let v = inv * dir.dot(q);
    if v <= 1e-5 || u + v >= 1.0 - 1e-5 {
        return false;
    }
    let t = inv * e2.dot(q);
    t > 1e-5 && t < 1.0 - 1e-5
}
