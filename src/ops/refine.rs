//! Topology refinement operations: `extrude`, `inset`, `bevel`, `loop_cut`, `bridge`, `weld`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::dsl::{
    BridgeInterp, FaceStrength, InsetBoundaryMode, RegionMode, SelDomain, SelExpr, Span, WeldMode,
};
use crate::math::{EPS, Vec3};
use crate::mesh::select::{eval_selection, expand_edge_ring};
use crate::mesh::{EdgeKey, Origin, PolyMesh, SelectionGroup};

// ============================================================================
// EXTRUDE (faces or edges)
// ============================================================================

pub fn apply_extrude(
    mesh: &mut PolyMesh,
    op_id: &str,
    sel_expr: &SelExpr,
    dist: f64,
    dir: Option<Vec3>,
    mode: RegionMode,
    span: &Span,
) -> Result<(), String> {
    let sel = eval_selection(mesh, sel_expr, SelDomain::Faces)?;
    match sel.domain {
        SelDomain::Faces => extrude_faces(mesh, op_id, &sel.faces, dist, dir, mode, span),
        SelDomain::Edges => extrude_edges(mesh, op_id, &sel.edges, dist, dir, span),
        SelDomain::Verts => {
            let faces = sel.to_face_indices(mesh);
            if !faces.is_empty() {
                extrude_faces(mesh, op_id, &faces, dist, dir, mode, span)
            } else {
                let edges = sel.to_edge_keys(mesh);
                if edges.is_empty() {
                    return Err("extrude selection matched zero faces or edges".to_string());
                }
                extrude_edges(mesh, op_id, &edges, dist, dir, span)
            }
        }
    }
}

fn extrude_faces(
    mesh: &mut PolyMesh,
    op_id: &str,
    selected_faces: &BTreeSet<usize>,
    dist: f64,
    dir: Option<Vec3>,
    mode: RegionMode,
    span: &Span,
) -> Result<(), String> {
    if selected_faces.is_empty() {
        return Err("extrude selection matched zero faces".to_string());
    }

    let mut caps_group = BTreeSet::new();
    let mut sides_group = BTreeSet::new();
    let mut rim_group = BTreeSet::new();
    let mut base_group = BTreeSet::new();
    let mut verts_group = BTreeSet::new();

    match mode {
        RegionMode::Individual => {
            let face_list: Vec<usize> = selected_faces.iter().copied().collect();
            for fi in face_list {
                let orig_f = mesh.faces[fi].clone();
                let n = dir
                    .and_then(|d| d.try_normalized())
                    .unwrap_or_else(|| mesh.face_normal(fi));
                let offset = n * dist;

                let mut new_verts = Vec::with_capacity(orig_f.verts.len());
                for (ci, &vi) in orig_f.verts.iter().enumerate() {
                    let orig_vid = mesh.verts[vi].id.clone();
                    let new_pos = mesh.verts[vi].pos + offset;
                    let nvi = mesh.add_vert_unique(
                        format!("{op_id}.v.{}.c{ci}", orig_f.id),
                        new_pos,
                        Origin {
                            op_id: Some(op_id.to_string()),
                            span: span.clone(),
                            parents: vec![orig_vid],
                        },
                    );
                    verts_group.insert(mesh.verts[nvi].id.clone());
                    new_verts.push(nvi);
                }

                // Side quads around all edges of the face
                let nv = orig_f.verts.len();
                for k in 0..nv {
                    let a = orig_f.verts[k];
                    let b = orig_f.verts[(k + 1) % nv];
                    let na = new_verts[k];
                    let nb = new_verts[(k + 1) % nv];
                    let sfi = mesh.add_face_unique(
                        format!("{op_id}.side.{}.e{k}", orig_f.id),
                        vec![a, b, nb, na],
                        Origin {
                            op_id: Some(op_id.to_string()),
                            span: span.clone(),
                            parents: vec![orig_f.id.clone()],
                        },
                        orig_f.strength,
                    );
                    sides_group.insert(mesh.faces[sfi].id.clone());
                    rim_group.insert(mesh.edge_key_from_indices(na, nb));
                    base_group.insert(mesh.edge_key_from_indices(a, b));
                }

                // Replace original face with cap face
                let cap_id = format!("{op_id}.cap.{}", orig_f.id);
                mesh.faces[fi].id = cap_id.clone();
                mesh.faces[fi].verts = new_verts;
                mesh.faces[fi].origin = Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![orig_f.id],
                };
                caps_group.insert(cap_id);
            }
            mesh.rebuild_indices();
        }
        RegionMode::Region => {
            // Compute average normal across selected faces
            let avg_n = if let Some(d) = dir.and_then(|v| v.try_normalized()) {
                d
            } else {
                let mut acc = Vec3::ZERO;
                for &fi in selected_faces {
                    acc += mesh.face_normal(fi);
                }
                acc.try_normalized().unwrap_or(Vec3::Y)
            };
            let offset = avg_n * dist;

            // Count edge usage inside the selected face region to find boundary edges
            let mut sel_edge_count: BTreeMap<EdgeKey, usize> = BTreeMap::new();
            let mut region_verts: BTreeSet<usize> = BTreeSet::new();
            for &fi in selected_faces {
                for &vi in &mesh.faces[fi].verts {
                    region_verts.insert(vi);
                }
                for (_, _, ek) in mesh.face_edges(fi) {
                    *sel_edge_count.entry(ek).or_insert(0) += 1;
                }
            }

            // Determine which vertices are strictly interior to the region vs on the boundary
            // (a vertex is interior only if ALL faces touching it in the whole mesh are in selected_faces)
            let v2f = mesh.vert_to_faces();
            let mut vert_map: BTreeMap<usize, usize> = BTreeMap::new();
            for &vi in &region_verts {
                let all_selected = v2f[vi].iter().all(|f| selected_faces.contains(f));
                if all_selected && !v2f[vi].is_empty() {
                    // Move interior vertex directly (no duplicate needed)
                    mesh.verts[vi].pos = (mesh.verts[vi].pos + offset).canon();
                    vert_map.insert(vi, vi);
                } else {
                    let orig_vid = mesh.verts[vi].id.clone();
                    let new_pos = mesh.verts[vi].pos + offset;
                    let nvi = mesh.add_vert_unique(
                        format!("{op_id}.v.{orig_vid}"),
                        new_pos,
                        Origin {
                            op_id: Some(op_id.to_string()),
                            span: span.clone(),
                            parents: vec![orig_vid],
                        },
                    );
                    verts_group.insert(mesh.verts[nvi].id.clone());
                    vert_map.insert(vi, nvi);
                }
            }

            // Build side quads along every boundary edge of the selected region
            let face_list: Vec<usize> = selected_faces.iter().copied().collect();
            for &fi in &face_list {
                let orig_f = mesh.faces[fi].clone();
                let nv = orig_f.verts.len();
                for k in 0..nv {
                    let a = orig_f.verts[k];
                    let b = orig_f.verts[(k + 1) % nv];
                    let ek = mesh.edge_key_from_indices(a, b);
                    if sel_edge_count.get(&ek).copied().unwrap_or(0) == 1 {
                        let na = vert_map[&a];
                        let nb = vert_map[&b];
                        let sfi = mesh.add_face_unique(
                            format!("{op_id}.side.{}.e{k}", orig_f.id),
                            vec![a, b, nb, na],
                            Origin {
                                op_id: Some(op_id.to_string()),
                                span: span.clone(),
                                parents: vec![orig_f.id.clone()],
                            },
                            orig_f.strength,
                        );
                        sides_group.insert(mesh.faces[sfi].id.clone());
                        rim_group.insert(mesh.edge_key_from_indices(na, nb));
                        base_group.insert(ek);
                    }
                }
            }

            // Update selected faces in-place to become the cap faces
            for &fi in &face_list {
                let orig_id = mesh.faces[fi].id.clone();
                let new_verts: Vec<usize> = mesh.faces[fi]
                    .verts
                    .iter()
                    .map(|vi| vert_map[vi])
                    .collect();
                let cap_id = format!("{op_id}.cap.{orig_id}");
                mesh.faces[fi].id = cap_id.clone();
                mesh.faces[fi].verts = new_verts;
                mesh.faces[fi].origin = Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![orig_id],
                };
                caps_group.insert(cap_id);
            }
            mesh.rebuild_indices();
        }
    }

    mesh.groups
        .insert(format!("{op_id}.caps"), SelectionGroup::faces(caps_group));
    mesh.groups
        .insert(format!("{op_id}.sides"), SelectionGroup::faces(sides_group));
    mesh.groups
        .insert(format!("{op_id}.rim"), SelectionGroup::edges(rim_group));
    mesh.groups
        .insert(format!("{op_id}.base"), SelectionGroup::edges(base_group));
    mesh.groups
        .insert(format!("{op_id}.verts"), SelectionGroup::verts(verts_group));

    Ok(())
}

fn extrude_edges(
    mesh: &mut PolyMesh,
    op_id: &str,
    selected_edges: &BTreeSet<EdgeKey>,
    dist: f64,
    dir: Option<Vec3>,
    span: &Span,
) -> Result<(), String> {
    if selected_edges.is_empty() {
        return Err("extrude selection matched zero edges".to_string());
    }
    let adj = mesh.edge_adjacency();

    // Collect directed edge orientations from adjacent faces so new quads match mesh winding
    let mut directed: Vec<(usize, usize, EdgeKey, Vec3)> = Vec::new();
    let mut edge_verts: BTreeSet<usize> = BTreeSet::new();
    let mut avg_n = Vec3::ZERO;

    for ek in selected_edges {
        let Some(&va) = mesh.vert_index.get(&ek.a) else {
            continue;
        };
        let Some(&vb) = mesh.vert_index.get(&ek.b) else {
            continue;
        };
        edge_verts.insert(va);
        edge_verts.insert(vb);
        if let Some(inc) = adj.get(ek) {
            // For a boundary edge (va -> vb in its face), the adjacent quad runs (vb, va, nva, nvb)
            let (fi, _, fa, fb) = inc[0];
            let fn_ = mesh.face_normal(fi);
            avg_n += fn_;
            directed.push((fb, fa, ek.clone(), fn_));
        } else {
            directed.push((va, vb, ek.clone(), Vec3::Y));
        }
    }

    let move_dir = dir
        .and_then(|d| d.try_normalized())
        .unwrap_or_else(|| avg_n.try_normalized().unwrap_or(Vec3::Y));
    let offset = move_dir * dist;

    let mut vert_map = BTreeMap::new();
    let mut verts_group = BTreeSet::new();
    for &vi in &edge_verts {
        let orig_vid = mesh.verts[vi].id.clone();
        let nvi = mesh.add_vert_unique(
            format!("{op_id}.v.{orig_vid}"),
            mesh.verts[vi].pos + offset,
            Origin {
                op_id: Some(op_id.to_string()),
                span: span.clone(),
                parents: vec![orig_vid],
            },
        );
        verts_group.insert(mesh.verts[nvi].id.clone());
        vert_map.insert(vi, nvi);
    }

    let mut sides_group = BTreeSet::new();
    let mut rim_group = BTreeSet::new();
    for (a, b, ek, _) in directed {
        let na = vert_map[&a];
        let nb = vert_map[&b];
        let sfi = mesh.add_face_unique(
            format!("{op_id}.side.{}__{}", ek.a, ek.b),
            vec![a, b, nb, na],
            Origin {
                op_id: Some(op_id.to_string()),
                span: span.clone(),
                parents: vec![ek.a.clone(), ek.b.clone()],
            },
            FaceStrength::Medium,
        );
        sides_group.insert(mesh.faces[sfi].id.clone());
        rim_group.insert(mesh.edge_key_from_indices(na, nb));
    }

    mesh.groups
        .insert(format!("{op_id}.sides"), SelectionGroup::faces(sides_group));
    mesh.groups
        .insert(format!("{op_id}.rim"), SelectionGroup::edges(rim_group));
    mesh.groups
        .insert(format!("{op_id}.verts"), SelectionGroup::verts(verts_group));
    Ok(())
}

// ============================================================================
// INSET (faces, region or individual)
// ============================================================================

#[allow(clippy::too_many_arguments)]
pub fn apply_inset(
    mesh: &mut PolyMesh,
    op_id: &str,
    sel_expr: &SelExpr,
    amount: f64,
    depth: f64,
    mode: RegionMode,
    boundary: InsetBoundaryMode,
    span: &Span,
) -> Result<(), String> {
    if amount < 0.0 {
        return Err(format!("inset amount must be non-negative, got {amount}"));
    }
    let sel = eval_selection(mesh, sel_expr, SelDomain::Faces)?;
    let selected_faces = sel.to_face_indices(mesh);
    if selected_faces.is_empty() {
        return Err("inset selection matched zero faces".to_string());
    }

    let mut inner_group = BTreeSet::new();
    let mut border_group = BTreeSet::new();
    let mut rim_group = BTreeSet::new();
    let mut outer_rim_group = BTreeSet::new();

    match mode {
        RegionMode::Individual => {
            let face_list: Vec<usize> = selected_faces.iter().copied().collect();
            for fi in face_list {
                let orig_f = mesh.faces[fi].clone();
                let fn_ = mesh.face_normal(fi);
                let centroid = mesh.face_centroid(fi);
                let nv = orig_f.verts.len();

                let mut new_verts = Vec::with_capacity(nv);
                for k in 0..nv {
                    let prev = mesh.verts[orig_f.verts[(k + nv - 1) % nv]].pos;
                    let curr = mesh.verts[orig_f.verts[k]].pos;
                    let next = mesh.verts[orig_f.verts[(k + 1) % nv]].pos;
                    let inset_pos = compute_corner_inset(prev, curr, next, fn_, centroid, amount)
                        + fn_ * depth;
                    let nvi = mesh.add_vert_unique(
                        format!("{op_id}.v.{}.c{k}", orig_f.id),
                        inset_pos,
                        Origin {
                            op_id: Some(op_id.to_string()),
                            span: span.clone(),
                            parents: vec![mesh.verts[orig_f.verts[k]].id.clone()],
                        },
                    );
                    new_verts.push(nvi);
                }

                for k in 0..nv {
                    let a = orig_f.verts[k];
                    let b = orig_f.verts[(k + 1) % nv];
                    let na = new_verts[k];
                    let nb = new_verts[(k + 1) % nv];
                    let bfi = mesh.add_face_unique(
                        format!("{op_id}.border.{}.e{k}", orig_f.id),
                        vec![a, b, nb, na],
                        Origin {
                            op_id: Some(op_id.to_string()),
                            span: span.clone(),
                            parents: vec![orig_f.id.clone()],
                        },
                        orig_f.strength,
                    );
                    border_group.insert(mesh.faces[bfi].id.clone());
                    rim_group.insert(mesh.edge_key_from_indices(na, nb));
                    outer_rim_group.insert(mesh.edge_key_from_indices(a, b));
                }

                let inner_id = format!("{op_id}.inner.{}", orig_f.id);
                mesh.faces[fi].id = inner_id.clone();
                mesh.faces[fi].verts = new_verts;
                mesh.faces[fi].origin = Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![orig_f.id],
                };
                inner_group.insert(inner_id);
            }
            mesh.rebuild_indices();
        }
        RegionMode::Region => {
            let adj = mesh.edge_adjacency();
            let mut sel_edge_count: BTreeMap<EdgeKey, usize> = BTreeMap::new();
            let mut region_verts = BTreeSet::new();
            let mut avg_n = Vec3::ZERO;
            let mut region_center = Vec3::ZERO;
            for &fi in &selected_faces {
                avg_n += mesh.face_normal(fi);
                region_center += mesh.face_centroid(fi);
                for &vi in &mesh.faces[fi].verts {
                    region_verts.insert(vi);
                }
                for (_, _, ek) in mesh.face_edges(fi) {
                    *sel_edge_count.entry(ek).or_insert(0) += 1;
                }
            }
            avg_n = avg_n.try_normalized().unwrap_or(Vec3::Y);
            region_center = region_center / (selected_faces.len() as f64);

            // Directed boundary edges of the selected region
            let mut boundary_edges: Vec<(usize, usize, usize, usize, EdgeKey)> = Vec::new();
            let mut boundary_next: BTreeMap<usize, usize> = BTreeMap::new();
            let mut boundary_prev: BTreeMap<usize, usize> = BTreeMap::new();
            let mut boundary_verts: BTreeSet<usize> = BTreeSet::new();

            for &fi in &selected_faces {
                let f = &mesh.faces[fi];
                let nv = f.verts.len();
                for k in 0..nv {
                    let a = f.verts[k];
                    let b = f.verts[(k + 1) % nv];
                    let ek = mesh.edge_key_from_indices(a, b);
                    if sel_edge_count[&ek] == 1 {
                        let is_mesh_boundary = adj.get(&ek).is_some_and(|v| v.len() == 1);
                        if matches!(boundary, InsetBoundaryMode::Keep) && is_mesh_boundary {
                            continue;
                        }
                        boundary_edges.push((fi, k, a, b, ek.clone()));
                        boundary_next.insert(a, b);
                        boundary_prev.insert(b, a);
                        boundary_verts.insert(a);
                        boundary_verts.insert(b);
                    }
                }
            }

            // Create inset vertices for boundary vertices; shift interior vertices by depth along normal
            let mut vert_map: BTreeMap<usize, usize> = BTreeMap::new();
            for &vi in &region_verts {
                if boundary_verts.contains(&vi) {
                    let curr = mesh.verts[vi].pos;
                    let prev = boundary_prev
                        .get(&vi)
                        .map(|&p| mesh.verts[p].pos)
                        .unwrap_or(curr);
                    let next = boundary_next
                        .get(&vi)
                        .map(|&n| mesh.verts[n].pos)
                        .unwrap_or(curr);
                    let inset_pos =
                        compute_corner_inset(prev, curr, next, avg_n, region_center, amount)
                            + avg_n * depth;
                    let orig_vid = mesh.verts[vi].id.clone();
                    let nvi = mesh.add_vert_unique(
                        format!("{op_id}.v.{orig_vid}"),
                        inset_pos,
                        Origin {
                            op_id: Some(op_id.to_string()),
                            span: span.clone(),
                            parents: vec![orig_vid],
                        },
                    );
                    vert_map.insert(vi, nvi);
                } else {
                    mesh.verts[vi].pos = (mesh.verts[vi].pos + avg_n * depth).canon();
                    vert_map.insert(vi, vi);
                }
            }

            // Border quads along boundary edges
            for (fi, k, a, b, ek) in boundary_edges {
                let na = vert_map[&a];
                let nb = vert_map[&b];
                let orig_fid = mesh.faces[fi].id.clone();
                let strength = mesh.faces[fi].strength;
                let bfi = mesh.add_face_unique(
                    format!("{op_id}.border.{orig_fid}.e{k}"),
                    vec![a, b, nb, na],
                    Origin {
                        op_id: Some(op_id.to_string()),
                        span: span.clone(),
                        parents: vec![orig_fid],
                    },
                    strength,
                );
                border_group.insert(mesh.faces[bfi].id.clone());
                rim_group.insert(mesh.edge_key_from_indices(na, nb));
                outer_rim_group.insert(ek);
            }

            // Update selected faces to inner faces
            for &fi in &selected_faces {
                let orig_id = mesh.faces[fi].id.clone();
                let new_verts: Vec<usize> = mesh.faces[fi]
                    .verts
                    .iter()
                    .map(|vi| vert_map[vi])
                    .collect();
                let inner_id = format!("{op_id}.inner.{orig_id}");
                mesh.faces[fi].id = inner_id.clone();
                mesh.faces[fi].verts = new_verts;
                mesh.faces[fi].origin = Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![orig_id],
                };
                inner_group.insert(inner_id);
            }
            mesh.rebuild_indices();
        }
    }

    mesh.groups
        .insert(format!("{op_id}.inner"), SelectionGroup::faces(inner_group));
    mesh.groups.insert(
        format!("{op_id}.border"),
        SelectionGroup::faces(border_group),
    );
    mesh.groups
        .insert(format!("{op_id}.rim"), SelectionGroup::edges(rim_group));
    mesh.groups.insert(
        format!("{op_id}.outer_rim"),
        SelectionGroup::edges(outer_rim_group),
    );
    Ok(())
}

/// Compute inward miter offset of corner `curr` given `prev -> curr -> next` (CCW around `normal`).
fn compute_corner_inset(
    prev: Vec3,
    curr: Vec3,
    next: Vec3,
    normal: Vec3,
    fallback_center: Vec3,
    amount: f64,
) -> Vec3 {
    let e_in = (curr - prev).try_normalized();
    let e_out = (next - curr).try_normalized();
    if let (Some(d1), Some(d2)) = (e_in, e_out) {
        // Inward edge normals in the plane of `normal`
        let in1 = normal.cross(d1).try_normalized().unwrap_or(Vec3::ZERO);
        let in2 = normal.cross(d2).try_normalized().unwrap_or(Vec3::ZERO);
        let bis = in1 + in2;
        if let Some(bis_n) = bis.try_normalized() {
            let cos_half = bis_n.dot(in1).max(0.25);
            let miter_len = (amount / cos_half).min(amount * 2.5);
            return curr + bis_n * miter_len;
        }
    }
    let to_c = (fallback_center - curr).try_normalized().unwrap_or(Vec3::ZERO);
    curr + to_c * amount
}

// ============================================================================
// BEVEL (edges & vertices, segments, superellipse profile, overlap validation)
// ============================================================================

pub fn apply_bevel(
    mesh: &mut PolyMesh,
    op_id: &str,
    sel_expr: &SelExpr,
    width: f64,
    segments: usize,
    profile: f64,
    span: &Span,
) -> Result<(), String> {
    if width <= EPS {
        return Err(format!("bevel width must be positive, got {width}"));
    }
    let segments = segments.max(1);
    let profile = profile.clamp(0.0, 1.0);
    let sel = eval_selection(mesh, sel_expr, SelDomain::Edges)?;
    match sel.domain {
        SelDomain::Verts => bevel_verts(mesh, op_id, &sel.verts, width, segments, profile, span),
        _ => {
            let edges = sel.to_edge_keys(mesh);
            if edges.is_empty() {
                return Err("bevel selection matched zero edges".to_string());
            }
            bevel_edges(mesh, op_id, &edges, width, segments, profile, span)
        }
    }
}

/// Evaluate superellipse profile point between `p0` and `p1` with corner apex `apex`.
/// `profile = 0.5` is a circular arc; `0.0` concave; `1.0` sharp miter.
fn eval_bevel_profile(p0: Vec3, p1: Vec3, apex: Vec3, t: f64, profile: f64) -> Vec3 {
    if t <= 0.0 {
        return p0;
    }
    if t >= 1.0 {
        return p1;
    }
    let u = p0 - apex;
    let v = p1 - apex;
    // Map profile in [0, 1] to superellipse weights (x, y) on quarter curve
    let theta = t * std::f64::consts::FRAC_PI_2;
    let (s, c) = theta.sin_cos();
    let circ_x = 1.0 - s;
    let circ_y = 1.0 - c;
    let lin_x = 1.0 - t;
    let lin_y = t;
    let (wx, wy) = if (profile - 0.5).abs() < 1e-6 {
        (circ_x, circ_y)
    } else if profile < 0.5 {
        if profile >= 0.25 {
            let a = (profile - 0.25) / 0.25;
            (lin_x * (1.0 - a) + circ_x * a, lin_y * (1.0 - a) + circ_y * a)
        } else {
            // Concave quarter-circle: (cos(theta), sin(theta)) bows cleanly inward past the chord
            let a = (0.25 - profile) / 0.25;
            let conc_x = c;
            let conc_y = s;
            (lin_x * (1.0 - a) + conc_x * a, lin_y * (1.0 - a) + conc_y * a)
        }
    } else {
        // profile in (0.5, 1.0]: blend between circular (0.5) and sharp support corner
        // (capped at 0.90 blend so multi-segment corner patches never collapse to zero area)
        let sharp_x = if t < 0.5 { 1.0 - 2.0 * t } else { 0.0 };
        let sharp_y = if t > 0.5 { 2.0 * t - 1.0 } else { 0.0 };
        let a = ((profile - 0.5) / 0.5) * 0.90;
        (
            circ_x * (1.0 - a) + sharp_x * a,
            circ_y * (1.0 - a) + sharp_y * a,
        )
    };
    (apex + u * wx + v * wy).canon()
}

fn bevel_edges(
    mesh: &mut PolyMesh,
    op_id: &str,
    bevel_set: &BTreeSet<EdgeKey>,
    width: f64,
    segments: usize,
    profile: f64,
    span: &Span,
) -> Result<(), String> {
    let adj = mesh.edge_adjacency();
    let orig_verts: Vec<Vec3> = mesh.verts.iter().map(|v| v.pos).collect();
    let orig_vert_ids: Vec<String> = mesh.verts.iter().map(|v| v.id.clone()).collect();
    let orig_faces = mesh.faces.clone();
    let orig_face_normals: Vec<Vec3> = (0..orig_faces.len()).map(|fi| mesh.face_normal(fi)).collect();

    // Validate every beveled edge exists and is manifold (shared by 2 faces)
    let mut valid_bevel: BTreeSet<EdgeKey> = BTreeSet::new();
    for ek in bevel_set {
        let Some(inc) = adj.get(ek) else {
            return Err(format!("bevel edge {ek} does not exist"));
        };
        if inc.len() == 2 {
            valid_bevel.insert(ek.clone());
        } else if inc.len() > 2 {
            return Err(format!(
                "bevel_non_manifold: edge {ek} is shared by {} faces (expected 2)",
                inc.len()
            ));
        }
    }
    if valid_bevel.is_empty() {
        return Err("bevel selection contains no interior manifold edges".to_string());
    }

    // Check bevel overlap against every edge that will be shortened!
    // Each vertex with incident beveled edges pushes face corners along incident edges.
    let mut vert_bevel_edges: BTreeMap<usize, Vec<EdgeKey>> = BTreeMap::new();
    for ek in &valid_bevel {
        let a = mesh.vert_index[&ek.a];
        let b = mesh.vert_index[&ek.b];
        vert_bevel_edges.entry(a).or_default().push(ek.clone());
        vert_bevel_edges.entry(b).or_default().push(ek.clone());
    }

    // For each face corner `(fi, ci)` where vertex `vi` has >= 1 beveled edge:
    // compute the offset position of corner `(fi, ci)` inside face `fi`.
    let mut corner_offset_pos: BTreeMap<(usize, usize), Vec3> = BTreeMap::new();
    let mut edge_trim_dist: BTreeMap<(EdgeKey, usize), f64> = BTreeMap::new();

    for (fi, f) in orig_faces.iter().enumerate() {
        let nv = f.verts.len();
        let fn_ = orig_face_normals[fi];
        for ci in 0..nv {
            let vi = f.verts[ci];
            if !vert_bevel_edges.contains_key(&vi) {
                continue;
            }
            let prev_v = f.verts[(ci + nv - 1) % nv];
            let next_v = f.verts[(ci + 1) % nv];
            let e_prev = EdgeKey::new(&orig_vert_ids[prev_v], &orig_vert_ids[vi]);
            let e_next = EdgeKey::new(&orig_vert_ids[vi], &orig_vert_ids[next_v]);
            let prev_bev = valid_bevel.contains(&e_prev);
            let next_bev = valid_bevel.contains(&e_next);

            let p = orig_verts[vi];
            let p_prev = orig_verts[prev_v];
            let p_next = orig_verts[next_v];

            let new_p = match (prev_bev, next_bev) {
                (false, false) => p,
                (true, false) => {
                    // Slide along `e_next` (from vi toward next_v) so perpendicular distance to `e_prev` is `width`
                    let d_bev = (p_prev - p).normalized();
                    let d_slide = (p_next - p).normalized();
                    let sin_ang = d_bev.cross(d_slide).len().max(0.25);
                    let slide_dist = width / sin_ang;
                    let entry = edge_trim_dist.entry((e_next.clone(), vi)).or_insert(0.0);
                    *entry = entry.max(slide_dist);
                    p + d_slide * slide_dist
                }
                (false, true) => {
                    // Slide along `e_prev` (from vi toward prev_v)
                    let d_bev = (p_next - p).normalized();
                    let d_slide = (p_prev - p).normalized();
                    let sin_ang = d_bev.cross(d_slide).len().max(0.25);
                    let slide_dist = width / sin_ang;
                    let entry = edge_trim_dist.entry((e_prev.clone(), vi)).or_insert(0.0);
                    *entry = entry.max(slide_dist);
                    p + d_slide * slide_dist
                }
                (true, true) => {
                    // Both edges of face `fi` meeting at `vi` are beveled -> miter inward in face plane!
                    let d_prev = (p_prev - p).normalized();
                    let d_next = (p_next - p).normalized();
                    let sin_ang = d_prev.cross(d_next).len().max(0.25);
                    let slide_dist = width / sin_ang;
                    let e1 = edge_trim_dist.entry((e_prev.clone(), vi)).or_insert(0.0);
                    *e1 = e1.max(slide_dist);
                    let e2 = edge_trim_dist.entry((e_next.clone(), vi)).or_insert(0.0);
                    *e2 = e2.max(slide_dist);
                    compute_corner_inset(p_prev, p, p_next, fn_, mesh.face_centroid(fi), width)
                }
            };
            corner_offset_pos.insert((fi, ci), new_p.canon());
        }
    }

    // Overlap check: on any edge (a, b), if trim_from_a + trim_from_b >= edge_len * 0.999 -> error!
    for (ek, inc) in &adj {
        let a = mesh.vert_index[&ek.a];
        let b = mesh.vert_index[&ek.b];
        let len = orig_verts[a].dist(orig_verts[b]);
        let ta = edge_trim_dist.get(&(ek.clone(), a)).copied().unwrap_or(0.0);
        let tb = edge_trim_dist.get(&(ek.clone(), b)).copied().unwrap_or(0.0);
        if ta + tb >= len * 0.999 && (ta > 0.0 || tb > 0.0) {
            let safe_w = (width * (len * 0.48) / (ta + tb).max(EPS)).max(0.0);
            let adj_face = &orig_faces[inc[0].0].id;
            return Err(format!(
                "bevel_overlap: bevel width {width:.4}m causes overlap along edge {ek} (length {len:.4}m, adjacent face '{adj_face}'); reduce width below {safe_w:.4}m"
            ));
        }
    }

    // For each vertex `vi` touching beveled edges, group its incident faces into fans
    // separated by beveled edges so non-beveled shared edges keep a single shared vertex!
    let v2f = mesh.vert_to_faces();
    // Map `(fi, ci) -> new vertex index`
    let mut corner_new_vid: BTreeMap<(usize, usize), usize> = BTreeMap::new();

    for (&vi, bev_list) in &vert_bevel_edges {
        let inc_faces = &v2f[vi];
        // Build cyclic adjacency among inc_faces across NON-beveled edges at `vi`
        let mut non_bev_links: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &fi in inc_faces {
            non_bev_links.entry(fi).or_default();
        }
        for &fi in inc_faces {
            for (ea, eb, ek) in mesh.face_edges(fi) {
                if (ea == vi || eb == vi) && !valid_bevel.contains(&ek)
                    && let Some(einc) = adj.get(&ek)
                {
                    for &(other_fi, _, _, _) in einc {
                        if other_fi != fi && non_bev_links.contains_key(&other_fi) {
                            non_bev_links.entry(fi).or_default().push(other_fi);
                        }
                    }
                }
            }
        }

        // Connected components of faces around `vi` across non-beveled edges
        let mut visited = BTreeSet::new();
        let mut fan_idx = 0usize;
        for &seed_fi in inc_faces {
            if !visited.insert(seed_fi) {
                continue;
            }
            let mut fan = vec![seed_fi];
            let mut q = VecDeque::new();
            q.push_back(seed_fi);
            while let Some(cur) = q.pop_front() {
                if let Some(ns) = non_bev_links.get(&cur) {
                    for &nf in ns {
                        if visited.insert(nf) {
                            fan.push(nf);
                            q.push_back(nf);
                        }
                    }
                }
            }

            // If this fan has only 1 beveled edge touching it (k == 1 termination and this fan touches both sides? No, k == 1 has 1 fan!):
            if bev_list.len() == 1 {
                // Single beveled edge terminates at `vi` -> split the two faces across that beveled edge into 2 verts,
                // OR keep `vi` itself as the termination apex! Keeping `vi` as apex gives clean bevel termination without splitting non-beveled faces!
                for &fi in &fan {
                    let ci = orig_faces[fi].verts.iter().position(|&v| v == vi).unwrap();
                    corner_new_vid.insert((fi, ci), vi);
                }
                continue;
            }

            // Average offset position across faces in this fan that had a beveled edge at `vi`
            let mut sum_pos = Vec3::ZERO;
            let mut count = 0usize;
            for &fi in &fan {
                let ci = orig_faces[fi].verts.iter().position(|&v| v == vi).unwrap();
                let nv = orig_faces[fi].verts.len();
                let prev_v = orig_faces[fi].verts[(ci + nv - 1) % nv];
                let next_v = orig_faces[fi].verts[(ci + 1) % nv];
                let e_prev = EdgeKey::new(&orig_vert_ids[prev_v], &orig_vert_ids[vi]);
                let e_next = EdgeKey::new(&orig_vert_ids[vi], &orig_vert_ids[next_v]);
                if valid_bevel.contains(&e_prev) || valid_bevel.contains(&e_next) {
                    sum_pos += corner_offset_pos[&(fi, ci)];
                    count += 1;
                }
            }
            let pos = if count > 0 {
                sum_pos / (count as f64)
            } else {
                orig_verts[vi]
            };

            let nvi = mesh.add_vert_unique(
                format!("{op_id}.v.{}.f{fan_idx}", orig_vert_ids[vi]),
                pos,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![orig_vert_ids[vi].clone()],
                },
            );
            fan_idx += 1;

            for &fi in &fan {
                let ci = orig_faces[fi].verts.iter().position(|&v| v == vi).unwrap();
                corner_new_vid.insert((fi, ci), nvi);
            }
        }
    }

    // Update original clipped faces IN PLACE (they keep their original stable IDs!)
    for (fi, face) in mesh.faces.iter_mut().enumerate().take(orig_faces.len()) {
        for (ci, v_slot) in face.verts.iter_mut().enumerate() {
            if let Some(&nvi) = corner_new_vid.get(&(fi, ci)) {
                *v_slot = nvi;
            }
        }
    }

    // Build profile vertex chains for every beveled edge endpoint: `(EdgeKey, end_vi) -> Vec<usize>` (length S + 1)
    // Cache by `(end_vi, min_fan_v, max_fan_v)` so k==2 bevel chains automatically share the exact same profile vertices!
    let mut edge_end_chains: BTreeMap<(EdgeKey, usize), Vec<usize>> = BTreeMap::new();
    let mut shared_k2_chains: BTreeMap<(usize, usize, usize), Vec<usize>> = BTreeMap::new();
    let mut strips_group = BTreeSet::new();
    let mut corners_group = BTreeSet::new();
    let mut all_bevel_faces = BTreeSet::new();
    let mut interior_bevel_edges = BTreeSet::new();
    let mut boundary_bevel_edges = BTreeSet::new();

    for ek in &valid_bevel {
        let inc = &adj[ek];
        // inc[0]: face f0 has edge (a0 -> b0). inc[1]: face f1 has edge (b0 -> a0) (opposite winding).
        let (f0, c0, a0, b0) = inc[0];
        let (f1, c1, _a1, _b1) = inc[1];
        let nv0 = orig_faces[f0].verts.len();
        let nv1 = orig_faces[f1].verts.len();

        // Corner indices in f0 and f1 corresponding to vertices a0 and b0:
        let f0_a = c0;
        let f0_b = (c0 + 1) % nv0;
        // In f1, edge is reversed: c1 is b0, (c1 + 1) % nv1 is a0 (for consistent winding)
        let (f1_a, f1_b) = if orig_faces[f1].verts[c1] == a0 {
            (c1, (c1 + 1) % nv1)
        } else {
            ((c1 + 1) % nv1, c1)
        };

        let va_f0 = corner_new_vid.get(&(f0, f0_a)).copied().unwrap_or(a0);
        let va_f1 = corner_new_vid.get(&(f1, f1_a)).copied().unwrap_or(a0);
        let vb_f0 = corner_new_vid.get(&(f0, f0_b)).copied().unwrap_or(b0);
        let vb_f1 = corner_new_vid.get(&(f1, f1_b)).copied().unwrap_or(b0);

        let edge_dir = (orig_verts[b0] - orig_verts[a0]).normalized();
        let chain_a = get_or_build_end_chain(
            mesh,
            op_id,
            ek,
            a0,
            &orig_vert_ids[a0],
            orig_verts[a0],
            edge_dir,
            va_f0,
            va_f1,
            segments,
            profile,
            vert_bevel_edges[&a0].len() == 2,
            &mut shared_k2_chains,
            span,
        );
        let chain_b = get_or_build_end_chain(
            mesh,
            op_id,
            ek,
            b0,
            &orig_vert_ids[b0],
            orig_verts[b0],
            edge_dir,
            vb_f0,
            vb_f1,
            segments,
            profile,
            vert_bevel_edges[&b0].len() == 2,
            &mut shared_k2_chains,
            span,
        );

        // Emit S strip faces between chain_a (at a0) and chain_b (at b0).
        // Face f0 traverses (va_f0 -> vb_f0), so the adjacent strip MUST traverse (vb_f0 -> va_f0),
        // i.e. (a_cur, a_nxt, b_nxt, b_cur)!
        for s in 0..segments {
            let a_cur = chain_a[s];
            let a_nxt = chain_a[s + 1];
            let b_cur = chain_b[s];
            let b_nxt = chain_b[s + 1];

            let verts = if a_cur == a_nxt && b_cur == b_nxt {
                continue;
            } else if a_cur == a_nxt {
                vec![a_cur, b_nxt, b_cur]
            } else if b_cur == b_nxt {
                vec![a_cur, a_nxt, b_cur]
            } else {
                vec![a_cur, a_nxt, b_nxt, b_cur]
            };

            let fid = mesh.add_face_unique(
                format!("{op_id}.strip.{}__{}.s{s}", ek.a, ek.b),
                verts,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![ek.a.clone(), ek.b.clone()],
                },
                FaceStrength::Weak,
            );
            let name = mesh.faces[fid].id.clone();
            strips_group.insert(name.clone());
            all_bevel_faces.insert(name);
            if s == 0 {
                boundary_bevel_edges.insert(mesh.edge_key_from_indices(a_cur, b_cur));
            } else {
                interior_bevel_edges.insert(mesh.edge_key_from_indices(a_cur, b_cur));
            }
            if s + 1 == segments {
                boundary_bevel_edges.insert(mesh.edge_key_from_indices(a_nxt, b_nxt));
            }
        }

        // Store chains oriented around each endpoint:
        // At a0, chain_a goes from f0 to f1; at b0, chain_b goes from f0 to f1.
        edge_end_chains.insert((ek.clone(), a0), chain_a);
        edge_end_chains.insert((ek.clone(), b0), chain_b);
    }

    // Build corner patches for every vertex with k >= 3 beveled edges!
    for (&vi, bev_list) in &vert_bevel_edges {
        if bev_list.len() < 3 {
            continue;
        }
        // Order beveled edges around `vi` cyclically in CCW order when viewed from outside.
        // We walk around `vi` using half-edges: start at a beveled edge, cross the face on its CCW side,
        // stepping through any non-beveled edges until hitting the next beveled edge.
        let ordered_sides = collect_corner_sides(
            mesh,
            vi,
            &orig_faces,
            &orig_vert_ids,
            &adj,
            &valid_bevel,
            &corner_new_vid,
            &edge_end_chains,
        );
        if ordered_sides.len() < 3 {
            continue;
        }
        let patch_faces = fill_bevel_corner_patch(
            mesh,
            op_id,
            &orig_vert_ids[vi],
            orig_verts[vi],
            &ordered_sides,
            segments,
            profile,
            span,
        );
        for fname in patch_faces {
            corners_group.insert(fname.clone());
            all_bevel_faces.insert(fname);
        }
    }

    // Clean up orphaned original vertices that were fully replaced by bevel vertices
    remove_unused_verts_from_op(mesh, &vert_bevel_edges);

    mesh.groups.insert(
        format!("{op_id}.strips"),
        SelectionGroup::faces(strips_group),
    );
    mesh.groups.insert(
        format!("{op_id}.corners"),
        SelectionGroup::faces(corners_group),
    );
    mesh.groups.insert(
        format!("{op_id}.faces"),
        SelectionGroup::faces(all_bevel_faces),
    );
    mesh.groups.insert(
        format!("{op_id}.edges"),
        SelectionGroup::edges(interior_bevel_edges),
    );
    mesh.groups.insert(
        format!("{op_id}.boundary"),
        SelectionGroup::edges(boundary_bevel_edges),
    );

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn get_or_build_end_chain(
    mesh: &mut PolyMesh,
    op_id: &str,
    ek: &EdgeKey,
    end_vi: usize,
    end_vid: &str,
    apex: Vec3,
    edge_dir: Vec3,
    v_start: usize,
    v_end: usize,
    segments: usize,
    profile: f64,
    share_k2: bool,
    cache: &mut BTreeMap<(usize, usize, usize), Vec<usize>>,
    span: &Span,
) -> Vec<usize> {
    if share_k2 && v_start != v_end {
        let key = if v_start < v_end {
            (end_vi, v_start, v_end)
        } else {
            (end_vi, v_end, v_start)
        };
        if let Some(existing) = cache.get(&key) {
            let mut ch = existing.clone();
            if ch[0] != v_start {
                ch.reverse();
            }
            return ch;
        }
        let ch = build_edge_end_chain(
            mesh, op_id, ek, end_vid, apex, edge_dir, v_start, v_end, segments, profile, span,
        );
        cache.insert(key, ch.clone());
        return ch;
    }
    build_edge_end_chain(
        mesh, op_id, ek, end_vid, apex, edge_dir, v_start, v_end, segments, profile, span,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_edge_end_chain(
    mesh: &mut PolyMesh,
    op_id: &str,
    ek: &EdgeKey,
    end_vid: &str,
    apex: Vec3,
    edge_dir: Vec3,
    v_start: usize,
    v_end: usize,
    segments: usize,
    profile: f64,
    span: &Span,
) -> Vec<usize> {
    if v_start == v_end {
        return vec![v_start; segments + 1];
    }
    let p0 = mesh.verts[v_start].pos;
    let p1 = mesh.verts[v_end].pos;
    // Project original vertex apex onto the cross-section plane perpendicular to the beveled edge
    let mid = (p0 + p1) * 0.5;
    let local_apex = apex + edge_dir * (mid - apex).dot(edge_dir);
    let mut chain = Vec::with_capacity(segments + 1);
    chain.push(v_start);
    for s in 1..segments {
        let t = (s as f64) / (segments as f64);
        let pos = eval_bevel_profile(p0, p1, local_apex, t, profile);
        let nvi = mesh.add_vert_unique(
            format!("{op_id}.p.{}__{}.{end_vid}.s{s}", ek.a, ek.b),
            pos,
            Origin {
                op_id: Some(op_id.to_string()),
                span: span.clone(),
                parents: vec![end_vid.to_string()],
            },
        );
        chain.push(nvi);
    }
    chain.push(v_end);
    chain
}

/// Walk cyclically around vertex `vi` to collect the `k` corner boundary chains (each of length `S + 1`)
/// oriented so the corner patch faces outward (CCW).
#[allow(clippy::too_many_arguments)]
fn collect_corner_sides(
    mesh: &PolyMesh,
    vi: usize,
    orig_faces: &[crate::mesh::Face],
    orig_vert_ids: &[String],
    adj: &BTreeMap<EdgeKey, Vec<(usize, usize, usize, usize)>>,
    valid_bevel: &BTreeSet<EdgeKey>,
    corner_new_vid: &BTreeMap<(usize, usize), usize>,
    edge_end_chains: &BTreeMap<(EdgeKey, usize), Vec<usize>>,
) -> Vec<Vec<usize>> {
    // On a beveled edge `ek`, the strip face runs `(a_cur, a_nxt, b_nxt, b_cur)`:
    // - At `a0`, the strip traverses `chain_a[s] -> chain_a[s+1]` (forward), so the corner patch
    //   adjacent to it MUST traverse `chain_a[s+1] -> chain_a[s]` (REVERSED!).
    // - At `b0`, the strip traverses `chain_b[s+1] -> chain_b[s]` (reversed), so the corner patch
    //   adjacent to it MUST traverse `chain_b[s] -> chain_b[s+1]` (FORWARD!).
    let mut directed_chains: Vec<Vec<usize>> = Vec::new();
    for ek in valid_bevel {
        let inc = &adj[ek];
        let (_, _, a0, b0) = inc[0];
        if a0 == vi
            && let Some(ch) = edge_end_chains.get(&(ek.clone(), vi))
        {
            let mut rev = ch.clone();
            rev.reverse();
            directed_chains.push(rev);
        } else if b0 == vi
            && let Some(ch) = edge_end_chains.get(&(ek.clone(), vi))
        {
            directed_chains.push(ch.clone());
        }
    }

    // Chain them end-to-start! If two chains don't touch directly (because a non-beveled edge sits between them
    // at `vi`), their shared fan vertex is still identical in `corner_new_vid`, so `end == start` holds automatically!
    let _ = (mesh, orig_faces, orig_vert_ids, corner_new_vid);
    if directed_chains.is_empty() {
        return Vec::new();
    }
    let mut ordered = vec![directed_chains.remove(0)];
    while !directed_chains.is_empty() {
        let last_v = *ordered.last().unwrap().last().unwrap();
        if let Some(pos) = directed_chains.iter().position(|c| c[0] == last_v) {
            ordered.push(directed_chains.remove(pos));
        } else {
            break;
        }
    }
    ordered
}

/// Fill a k-sided corner patch (each side has `S` edges, `S + 1` verts) using all-quad rings
/// down to base cases `S=1` (tri/quad/fan), `S=2` (k quads around center), or `S=3` (quad ring + inner k-gon).
#[allow(clippy::too_many_arguments)]
fn fill_bevel_corner_patch(
    mesh: &mut PolyMesh,
    op_id: &str,
    vert_id: &str,
    apex: Vec3,
    sides: &[Vec<usize>],
    segments: usize,
    profile: f64,
    span: &Span,
) -> Vec<String> {
    let mut created = Vec::new();
    let mut patch_counter = 0usize;
    let k = sides.len();

    // Compute smooth corner center position on the superellipse surface
    let corner_pts: Vec<Vec3> = sides.iter().map(|s| mesh.verts[s[0]].pos).collect();
    let avg_corner: Vec3 = corner_pts.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / (k as f64);
    let mid_pts: Vec<Vec3> = sides
        .iter()
        .map(|s| mesh.verts[s[s.len() / 2]].pos)
        .collect();
    let avg_mid: Vec3 = mid_pts.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / (k as f64);
    // Compute smooth corner center position that stays strictly convex for all profiles [0.0..1.0]:
    // `avg_mid` already follows the superellipse profile (bowing inward for profile < 0.25,
    // outward for profile > 0.25), so blending smoothly around `avg_mid` avoids saddle folds.
    let center_pos = if profile >= 0.5 {
        let a = (profile - 0.5) / 0.5;
        let round_c = avg_mid.lerp(apex, 0.22);
        round_c.lerp(apex, a * 0.75)
    } else if profile >= 0.25 {
        let a = (profile - 0.25) / 0.25;
        let round_c = avg_mid.lerp(apex, 0.22);
        avg_mid.lerp(round_c, a)
    } else {
        // Concave dish: bow center gently inward past `avg_mid`
        let a = (0.25 - profile) / 0.25;
        let dish_dir = avg_mid - avg_corner;
        avg_mid + dish_dir * (0.25 * a)
    };

    let mut cur_sides = sides.to_vec();
    let mut cur_s = segments;
    let mut ring_idx = 0usize;

    while cur_s >= 3 {
        let inner_s = cur_s - 2;
        // Build `k` inner sides of length `inner_s + 1` (sharing corners `q[j][inner_s] == q[j+1][0]`)
        let t_in = (1.5 / (cur_s as f64)).clamp(0.2, 0.55);
        let mut inner_corners = Vec::with_capacity(k);
        for (j, side) in cur_sides.iter().enumerate() {
            let p_corner = mesh.verts[side[0]].pos;
            let q_pos = p_corner.lerp(center_pos, t_in);
            let vi = mesh.add_vert_unique(
                format!("{op_id}.c.{vert_id}.r{ring_idx}.k{j}"),
                q_pos,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![vert_id.to_string()],
                },
            );
            inner_corners.push(vi);
        }

        let mut inner_sides: Vec<Vec<usize>> = Vec::with_capacity(k);
        for j in 0..k {
            let mut iside = Vec::with_capacity(inner_s + 1);
            iside.push(inner_corners[j]);
            let c0 = mesh.verts[inner_corners[j]].pos;
            let c1 = mesh.verts[inner_corners[(j + 1) % k]].pos;
            for t in 1..inner_s {
                let frac = (t as f64) / (inner_s as f64);
                let outer_p = mesh.verts[cur_sides[j][t + 1]].pos;
                let pos = c0.lerp(c1, frac).lerp(outer_p.lerp(center_pos, t_in), 0.35);
                let vi = mesh.add_vert_unique(
                    format!("{op_id}.c.{vert_id}.r{ring_idx}.s{j}_{t}"),
                    pos,
                    Origin {
                        op_id: Some(op_id.to_string()),
                        span: span.clone(),
                        parents: vec![vert_id.to_string()],
                    },
                );
                iside.push(vi);
            }
            iside.push(inner_corners[(j + 1) % k]);
            inner_sides.push(iside);
        }

        // Emit outer ring quads
        for j in 0..k {
            let prev_j = (j + k - 1) % k;
            // Corner quad at c_j
            let qv = vec![
                cur_sides[j][0],
                cur_sides[j][1],
                inner_sides[j][0],
                cur_sides[prev_j][cur_s - 1],
            ];
            let fi = mesh.add_face_unique(
                format!("{op_id}.corner.{vert_id}.p{patch_counter}"),
                qv,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![vert_id.to_string()],
                },
                FaceStrength::Weak,
            );
            created.push(mesh.faces[fi].id.clone());
            patch_counter += 1;

            // Side quads along side j
            for t in 0..inner_s {
                let sv = vec![
                    cur_sides[j][t + 1],
                    cur_sides[j][t + 2],
                    inner_sides[j][t + 1],
                    inner_sides[j][t],
                ];
                let fi = mesh.add_face_unique(
                    format!("{op_id}.corner.{vert_id}.p{patch_counter}"),
                    sv,
                    Origin {
                        op_id: Some(op_id.to_string()),
                        span: span.clone(),
                        parents: vec![vert_id.to_string()],
                    },
                    FaceStrength::Weak,
                );
                created.push(mesh.faces[fi].id.clone());
                patch_counter += 1;
            }
        }

        cur_sides = inner_sides;
        cur_s = inner_s;
        ring_idx += 1;
    }

    // Base cases: cur_s == 1 or cur_s == 2
    if cur_s == 2 {
        let c_vi = mesh.add_vert_unique(
            format!("{op_id}.c.{vert_id}.mid"),
            center_pos,
            Origin {
                op_id: Some(op_id.to_string()),
                span: span.clone(),
                parents: vec![vert_id.to_string()],
            },
        );
        for j in 0..k {
            let prev_j = (j + k - 1) % k;
            let qv = vec![
                cur_sides[j][0],
                cur_sides[j][1],
                c_vi,
                cur_sides[prev_j][1],
            ];
            let fi = mesh.add_face_unique(
                format!("{op_id}.corner.{vert_id}.p{patch_counter}"),
                qv,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![vert_id.to_string()],
                },
                FaceStrength::Weak,
            );
            created.push(mesh.faces[fi].id.clone());
            patch_counter += 1;
        }
    } else if cur_s == 1 {
        let loop_v: Vec<usize> = cur_sides.iter().map(|s| s[0]).collect();
        if k == 3 || k == 4 {
            let fi = mesh.add_face_unique(
                format!("{op_id}.corner.{vert_id}.p{patch_counter}"),
                loop_v,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![vert_id.to_string()],
                },
                FaceStrength::Weak,
            );
            created.push(mesh.faces[fi].id.clone());
        } else {
            let c_vi = mesh.add_vert_unique(
                format!("{op_id}.c.{vert_id}.mid"),
                center_pos,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![vert_id.to_string()],
                },
            );
            for j in 0..k {
                let tv = vec![loop_v[j], loop_v[(j + 1) % k], c_vi];
                let fi = mesh.add_face_unique(
                    format!("{op_id}.corner.{vert_id}.p{patch_counter}"),
                    tv,
                    Origin {
                        op_id: Some(op_id.to_string()),
                        span: span.clone(),
                        parents: vec![vert_id.to_string()],
                    },
                    FaceStrength::Weak,
                );
                created.push(mesh.faces[fi].id.clone());
                patch_counter += 1;
            }
        }
    }

    created
}

fn bevel_verts(
    mesh: &mut PolyMesh,
    op_id: &str,
    selected_verts: &BTreeSet<usize>,
    width: f64,
    _segments: usize,
    _profile: f64,
    span: &Span,
) -> Result<(), String> {
    if selected_verts.is_empty() {
        return Err("bevel selection matched zero vertices".to_string());
    }
    let adj = mesh.edge_adjacency();
    let v2f = mesh.vert_to_faces();
    let mut corners_group = BTreeSet::new();

    for &vi in selected_verts {
        let orig_pos = mesh.verts[vi].pos;
        let orig_id = mesh.verts[vi].id.clone();
        // Find all incident edges around `vi` in cyclic order
        let inc_faces = v2f[vi].clone();
        if inc_faces.len() < 3 {
            continue;
        }
        // Build edge -> offset vertex along that edge
        let mut edge_vert_map: BTreeMap<usize, usize> = BTreeMap::new();
        for &fi in &inc_faces {
            let f = &mesh.faces[fi];
            let nv = f.verts.len();
            let ci = f.verts.iter().position(|&v| v == vi).unwrap();
            for &nbr in &[f.verts[(ci + nv - 1) % nv], f.verts[(ci + 1) % nv]] {
                if let std::collections::btree_map::Entry::Vacant(e) = edge_vert_map.entry(nbr) {
                    let np = mesh.verts[nbr].pos;
                    let len = orig_pos.dist(np);
                    if width >= len * 0.99 {
                        return Err(format!(
                            "bevel_overlap: vertex bevel width {width:.4}m exceeds edge length {len:.4}m at vertex '{orig_id}'"
                        ));
                    }
                    let pos = orig_pos + (np - orig_pos).normalized() * width;
                    let nvi = mesh.add_vert_unique(
                        format!("{op_id}.v.{orig_id}.to_{}", mesh.verts[nbr].id),
                        pos,
                        Origin {
                            op_id: Some(op_id.to_string()),
                            span: span.clone(),
                            parents: vec![orig_id.clone()],
                        },
                    );
                    e.insert(nvi);
                }
            }
        }

        // Order neighbors cyclically around `vi` using incident faces
        // In each face `fi`, `prev -> vi -> next` means the corner cap traverses `v_next -> v_prev`.
        let mut next_map: BTreeMap<usize, usize> = BTreeMap::new();
        let mut first_v = None;
        for &fi in &inc_faces {
            let f = &mesh.faces[fi];
            let nv = f.verts.len();
            let ci = f.verts.iter().position(|&v| v == vi).unwrap();
            let prev = f.verts[(ci + nv - 1) % nv];
            let next = f.verts[(ci + 1) % nv];
            let vp = edge_vert_map[&prev];
            let vn = edge_vert_map[&next];
            next_map.insert(vn, vp);
            if first_v.is_none() {
                first_v = Some(vn);
            }

            // Replace corner `vi` in face `fi` with `(vp, vn)` -> split resulting pentagon cleanly into quad + tri (no n-gons!)
            let mut poly = Vec::with_capacity(nv + 1);
            for (k, &fv) in f.verts.iter().enumerate() {
                if k == ci {
                    poly.push(vp);
                    poly.push(vn);
                } else {
                    poly.push(fv);
                }
            }
            if poly.len() == 4 {
                mesh.faces[fi].verts = poly;
            } else if poly.len() == 5 {
                // Split pentagon into quad `(poly[0], poly[1], poly[2], poly[3])` + tri `(poly[0], poly[3], poly[4])`
                let fid_orig = mesh.faces[fi].id.clone();
                let strength = mesh.faces[fi].strength;
                mesh.faces[fi].verts = vec![poly[0], poly[1], poly[2], poly[3]];
                mesh.add_face_unique(
                    format!("{op_id}.split.{fid_orig}"),
                    vec![poly[0], poly[3], poly[4]],
                    Origin {
                        op_id: Some(op_id.to_string()),
                        span: span.clone(),
                        parents: vec![fid_orig],
                    },
                    strength,
                );
            }
        }

        // Reconstruct corner polygon from next_map
        let mut cap_loop = Vec::new();
        if let Some(start) = first_v {
            let mut cur = start;
            for _ in 0..next_map.len() {
                cap_loop.push(cur);
                if let Some(&nx) = next_map.get(&cur) {
                    cur = nx;
                    if cur == start {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        let _ = &adj;
        if cap_loop.len() == 3 || cap_loop.len() == 4 {
            let fi = mesh.add_face_unique(
                format!("{op_id}.corner.{orig_id}.p0"),
                cap_loop,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![orig_id],
                },
                FaceStrength::Weak,
            );
            corners_group.insert(mesh.faces[fi].id.clone());
        } else if cap_loop.len() > 4 {
            let cpos = cap_loop
                .iter()
                .map(|&v| mesh.verts[v].pos)
                .fold(Vec3::ZERO, |a, b| a + b)
                / (cap_loop.len() as f64);
            let cvi = mesh.add_vert_unique(
                format!("{op_id}.c.{orig_id}.mid"),
                cpos,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![orig_id.clone()],
                },
            );
            for j in 0..cap_loop.len() {
                let fi = mesh.add_face_unique(
                    format!("{op_id}.corner.{orig_id}.p{j}"),
                    vec![cap_loop[j], cap_loop[(j + 1) % cap_loop.len()], cvi],
                    Origin {
                        op_id: Some(op_id.to_string()),
                        span: span.clone(),
                        parents: vec![orig_id.clone()],
                    },
                    FaceStrength::Weak,
                );
                corners_group.insert(mesh.faces[fi].id.clone());
            }
        }
    }

    // Remove unused original beveled vertices
    let dummy: BTreeMap<usize, Vec<EdgeKey>> =
        selected_verts.iter().map(|&v| (v, Vec::new())).collect();
    remove_unused_verts_from_op(mesh, &dummy);

    mesh.groups.insert(
        format!("{op_id}.corners"),
        SelectionGroup::faces(corners_group.clone()),
    );
    mesh.groups
        .insert(format!("{op_id}.faces"), SelectionGroup::faces(corners_group));
    Ok(())
}

fn remove_unused_verts_from_op(mesh: &mut PolyMesh, candidates: &BTreeMap<usize, Vec<EdgeKey>>) {
    let mut used = vec![false; mesh.verts.len()];
    for f in &mesh.faces {
        for &vi in &f.verts {
            used[vi] = true;
        }
    }
    let to_drop: BTreeSet<usize> = candidates
        .keys()
        .copied()
        .filter(|&vi| vi < used.len() && !used[vi])
        .collect();
    if to_drop.is_empty() {
        return;
    }
    let mut remap = vec![0usize; mesh.verts.len()];
    let mut new_verts = Vec::with_capacity(mesh.verts.len() - to_drop.len());
    for (old_i, v) in mesh.verts.drain(..).enumerate() {
        if !to_drop.contains(&old_i) {
            remap[old_i] = new_verts.len();
            new_verts.push(v);
        }
    }
    mesh.verts = new_verts;
    for f in &mut mesh.faces {
        for vi in &mut f.verts {
            *vi = remap[*vi];
        }
    }
    mesh.rebuild_indices();
}

// ============================================================================
// LOOP CUT (splits quad edge ring into N+1 parallel strips)
// ============================================================================

pub fn apply_loop_cut(
    mesh: &mut PolyMesh,
    op_id: &str,
    sel_expr: &SelExpr,
    cuts: usize,
    offset: f64,
    slide: f64,
    span: &Span,
) -> Result<(), String> {
    let cuts = cuts.max(1);
    let sel = eval_selection(mesh, sel_expr, SelDomain::Edges)?;
    let seed_edges = sel.to_edge_keys(mesh);
    if seed_edges.is_empty() {
        return Err("loop_cut selection matched zero edges".to_string());
    }

    let ring = expand_edge_ring(mesh, &seed_edges);
    let adj = mesh.edge_adjacency();

    // Propagate consistent orientation `(a -> b)` across every edge in the ring!
    let mut edge_dir: BTreeMap<EdgeKey, (usize, usize)> = BTreeMap::new();
    let seed = seed_edges.iter().next().unwrap().clone();
    let seed_a = mesh.vert_index[&seed.a];
    let seed_b = mesh.vert_index[&seed.b];
    edge_dir.insert(seed.clone(), (seed_a, seed_b));

    let mut q = VecDeque::new();
    q.push_back(seed);
    let mut ring_faces: BTreeSet<usize> = BTreeSet::new();

    while let Some(ek) = q.pop_front() {
        let (ea, _eb) = edge_dir[&ek];
        let Some(inc) = adj.get(&ek) else {
            continue;
        };
        for &(fi, corner, _, _) in inc {
            let f = &mesh.faces[fi];
            if f.verts.len() != 4 {
                continue;
            }
            ring_faces.insert(fi);
            // Edge at `corner` runs `f.verts[corner] -> f.verts[(corner+1)%4]`
            let opp_k = (corner + 2) % 4;
            let oa = f.verts[opp_k];
            let ob = f.verts[(opp_k + 1) % 4];
            let opp_key = mesh.edge_key_from_indices(oa, ob);
            if ring.contains(&opp_key) && !edge_dir.contains_key(&opp_key) {
                // Opposite edge in CCW quad runs in the OPPOSITE direction to `corner`!
                // If `f.verts[corner] == ea` (same dir), then `ob` corresponds to `ea` and `oa` to `eb`.
                let (dir_a, dir_b) = if f.verts[corner] == ea {
                    (ob, oa)
                } else {
                    (oa, ob)
                };
                edge_dir.insert(opp_key.clone(), (dir_a, dir_b));
                q.push_back(opp_key);
            }
        }
    }

    if ring_faces.is_empty() {
        return Err("loop_cut seed edge is not adjacent to any quad faces".to_string());
    }

    // Create `cuts` new vertices on each ring edge at fractions `t_c`
    let shift = (offset + slide).clamp(-0.48, 0.48);
    let mut edge_cut_verts: BTreeMap<EdgeKey, Vec<usize>> = BTreeMap::new();
    for (ek, &(ea, eb)) in &edge_dir {
        let pa = mesh.verts[ea].pos;
        let pb = mesh.verts[eb].pos;
        let mut cvs = Vec::with_capacity(cuts);
        for c in 0..cuts {
            let base_t = ((c + 1) as f64) / ((cuts + 1) as f64);
            let t = (base_t + shift).clamp(0.02, 0.98);
            let pos = pa.lerp(pb, t);
            let vi = mesh.add_vert_unique(
                format!("{op_id}.v.{}__{}.c{c}", ek.a, ek.b),
                pos,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![ek.a.clone(), ek.b.clone()],
                },
            );
            cvs.push(vi);
        }
        edge_cut_verts.insert(ek.clone(), cvs);
    }

    // Split each quad face in `ring_faces` into `cuts + 1` sub-quads
    let mut all_loops = BTreeSet::new();
    let mut per_loop: Vec<BTreeSet<EdgeKey>> = vec![BTreeSet::new(); cuts];
    let mut new_faces_group = BTreeSet::new();

    let face_list: Vec<usize> = ring_faces.iter().copied().collect();
    for fi in face_list {
        let orig_f = mesh.faces[fi].clone();
        // Find which pair of opposite edges is in `edge_dir`
        let e0 = mesh.edge_key_from_indices(orig_f.verts[0], orig_f.verts[1]);
        let base_corner = if edge_dir.contains_key(&e0) { 0 } else { 1 };

        // Four corners starting from `base_corner`: c0 -> c1 is cut edge 1, c2 -> c3 is cut edge 2
        let c0 = orig_f.verts[base_corner];
        let c1 = orig_f.verts[(base_corner + 1) % 4];
        let c2 = orig_f.verts[(base_corner + 2) % 4];
        let c3 = orig_f.verts[(base_corner + 3) % 4];

        let k01 = mesh.edge_key_from_indices(c0, c1);
        let k23 = mesh.edge_key_from_indices(c2, c3);
        let (Some(d01), Some(d23)) = (edge_dir.get(&k01), edge_dir.get(&k23)) else {
            continue;
        };

        // Build vertex chain along c0 -> c1 (length cuts + 2)
        let mut chain_bot = Vec::with_capacity(cuts + 2);
        chain_bot.push(c0);
        if d01.0 == c0 {
            chain_bot.extend_from_slice(&edge_cut_verts[&k01]);
        } else {
            chain_bot.extend(edge_cut_verts[&k01].iter().rev().copied());
        }
        chain_bot.push(c1);

        // Build vertex chain along c3 -> c2 (aligned with c0 -> c1!)
        let mut chain_top = Vec::with_capacity(cuts + 2);
        chain_top.push(c3);
        if d23.0 == c3 {
            chain_top.extend_from_slice(&edge_cut_verts[&k23]);
        } else {
            chain_top.extend(edge_cut_verts[&k23].iter().rev().copied());
        }
        chain_top.push(c2);

        // Record loop edges
        for c in 0..cuts {
            let lek = mesh.edge_key_from_indices(chain_bot[c + 1], chain_top[c + 1]);
            all_loops.insert(lek.clone());
            per_loop[c].insert(lek);
        }

        // First sub-quad replaces face `fi` in-place
        let mut child_ids = Vec::with_capacity(cuts + 1);
        let p0_id = format!("{op_id}.{}.p0", orig_f.id);
        mesh.faces[fi].id = p0_id.clone();
        mesh.faces[fi].verts = vec![chain_bot[0], chain_bot[1], chain_top[1], chain_top[0]];
        mesh.faces[fi].origin = Origin {
            op_id: Some(op_id.to_string()),
            span: span.clone(),
            parents: vec![orig_f.id.clone()],
        };
        new_faces_group.insert(p0_id.clone());
        child_ids.push(p0_id);

        for p in 1..=cuts {
            let nfi = mesh.add_face_unique(
                format!("{op_id}.{}.p{p}", orig_f.id),
                vec![chain_bot[p], chain_bot[p + 1], chain_top[p + 1], chain_top[p]],
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![orig_f.id.clone()],
                },
                orig_f.strength,
            );
            let cid = mesh.faces[nfi].id.clone();
            new_faces_group.insert(cid.clone());
            child_ids.push(cid);
        }

        // Propagate split face membership into existing face groups so `@op.caps` etc. stay valid!
        for g in mesh.groups.values_mut() {
            if g.faces.remove(&orig_f.id) {
                g.faces.extend(child_ids.iter().cloned());
            }
        }
    }
    mesh.rebuild_indices();

    mesh.groups
        .insert(format!("{op_id}.loops"), SelectionGroup::edges(all_loops));
    for (c, lset) in per_loop.into_iter().enumerate() {
        mesh.groups
            .insert(format!("{op_id}.loop{c}"), SelectionGroup::edges(lset));
    }
    mesh.groups.insert(
        format!("{op_id}.faces"),
        SelectionGroup::faces(new_faces_group),
    );
    Ok(())
}

// ============================================================================
// BRIDGE (connect two edge loops with matching vertex counts)
// ============================================================================

#[allow(clippy::too_many_arguments)]
pub fn apply_bridge(
    mesh: &mut PolyMesh,
    op_id: &str,
    loop_a_expr: &SelExpr,
    loop_b_expr: &SelExpr,
    segments: usize,
    twist: i32,
    interp: BridgeInterp,
    span: &Span,
) -> Result<(), String> {
    let segments = segments.max(1);
    let edges_a = eval_selection(mesh, loop_a_expr, SelDomain::Edges)?.to_edge_keys(mesh);
    let edges_b = eval_selection(mesh, loop_b_expr, SelDomain::Edges)?.to_edge_keys(mesh);
    if edges_a.is_empty() || edges_b.is_empty() {
        return Err("bridge requires two non-empty edge loops".to_string());
    }

    let mut verts_a = order_edge_loop_verts(mesh, &edges_a)?;
    let mut verts_b = order_edge_loop_verts(mesh, &edges_b)?;
    if verts_a.len() != verts_b.len() {
        return Err(format!(
            "bridge edge loops have different vertex counts ({} vs {})",
            verts_a.len(),
            verts_b.len()
        ));
    }
    let n = verts_a.len();

    // Anchor loop A at its lexicographically smallest vertex ID for determinism
    let min_a = (0..n)
        .min_by(|&i, &j| mesh.verts[verts_a[i]].id.cmp(&mesh.verts[verts_a[j]].id))
        .unwrap();
    verts_a.rotate_left(min_a);

    // Orient loop A so bridge quads respect existing boundary face winding (if any)
    let adj = mesh.edge_adjacency();
    let ek_a0 = mesh.edge_key_from_indices(verts_a[0], verts_a[1]);
    if let Some(inc) = adj.get(&ek_a0)
        && inc.len() == 1
        && inc[0].2 == verts_a[0]
        && inc[0].3 == verts_a[1]
    {
        // Existing face already uses `verts_a[0] -> verts_a[1]`, so bridge must traverse `verts_a[1] -> verts_a[0]`
        verts_a.reverse();
        let min_a2 = (0..n)
            .min_by(|&i, &j| mesh.verts[verts_a[i]].id.cmp(&mesh.verts[verts_a[j]].id))
            .unwrap();
        verts_a.rotate_left(min_a2);
    }

    // Determine if loop B's winding is constrained by an adjacent existing boundary face:
    // Bridge quads are `(a=A[i], b=A[i+1], c=B[i+1], d=B[i])`, which traverse B's edge as `B[i+1] -> B[i]`.
    // Therefore, to oppose an existing face on loop B that traverses `(fa -> fb)`, `B` MUST traverse `fa -> fb`!
    let ek_b0 = mesh.edge_key_from_indices(verts_b[0], verts_b[1]);
    let b_constrained = if let Some(inc) = adj.get(&ek_b0)
        && inc.len() == 1
    {
        if inc[0].2 == verts_b[1] && inc[0].3 == verts_b[0] {
            verts_b.reverse();
        }
        true
    } else {
        false
    };

    // Find best alignment (rotation, plus direction if unconstrained) of loop B minimizing squared distances
    let rev_choices: &[bool] = if b_constrained { &[false] } else { &[false, true] };
    let mut best_b = verts_b.clone();
    let mut best_cost = f64::INFINITY;
    for &rev in rev_choices {
        let mut cand = verts_b.clone();
        if rev {
            cand.reverse();
        }
        for rot in 0..n {
            let mut cost = 0.0;
            for i in 0..n {
                let pa = mesh.verts[verts_a[i]].pos;
                let pb = mesh.verts[cand[(i + rot) % n]].pos;
                cost += pa.dist_sq(pb);
            }
            if cost < best_cost {
                best_cost = cost;
                let mut rotated = cand.clone();
                rotated.rotate_left(rot);
                best_b = rotated;
            }
        }
    }
    verts_b = best_b;
    let shift = twist.rem_euclid(n as i32) as usize;
    verts_b.rotate_left(shift);

    // Optional tangent directions for smooth Hermite interpolation
    let mut rings: Vec<Vec<usize>> = Vec::with_capacity(segments + 1);
    rings.push(verts_a.clone());

    let ca: Vec3 = verts_a
        .iter()
        .map(|&v| mesh.verts[v].pos)
        .fold(Vec3::ZERO, |a, b| a + b)
        / (n as f64);
    let cb: Vec3 = verts_b
        .iter()
        .map(|&v| mesh.verts[v].pos)
        .fold(Vec3::ZERO, |a, b| a + b)
        / (n as f64);
    let span_dir = (cb - ca).try_normalized().unwrap_or(Vec3::Y);
    let span_len = ca.dist(cb);

    for s in 1..segments {
        let t = (s as f64) / (segments as f64);
        let mut ring_v = Vec::with_capacity(n);
        for i in 0..n {
            let pa = mesh.verts[verts_a[i]].pos;
            let pb = mesh.verts[verts_b[i]].pos;
            let pos = match interp {
                BridgeInterp::Linear => pa.lerp(pb, t),
                BridgeInterp::Smooth => {
                    let h00 = 2.0 * t * t * t - 3.0 * t * t + 1.0;
                    let h10 = t * t * t - 2.0 * t * t + t;
                    let h01 = -2.0 * t * t * t + 3.0 * t * t;
                    let h11 = t * t * t - t * t;
                    let tang = span_dir * span_len;
                    pa * h00 + tang * h10 + pb * h01 + tang * h11
                }
            };
            let vi = mesh.add_vert_unique(
                format!("{op_id}.v.p{i}.s{s}"),
                pos,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![
                        mesh.verts[verts_a[i]].id.clone(),
                        mesh.verts[verts_b[i]].id.clone(),
                    ],
                },
            );
            ring_v.push(vi);
        }
        rings.push(ring_v);
    }
    rings.push(verts_b);

    let mut faces_group = BTreeSet::new();
    let mut loops_group = BTreeSet::new();

    for s in 0..segments {
        for i in 0..n {
            let j = (i + 1) % n;
            let a = rings[s][i];
            let b = rings[s][j];
            let c = rings[s + 1][j];
            let d = rings[s + 1][i];
            let fi = mesh.add_face_unique(
                format!("{op_id}.q{i}.s{s}"),
                vec![a, b, c, d],
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![mesh.verts[a].id.clone(), mesh.verts[d].id.clone()],
                },
                FaceStrength::Medium,
            );
            faces_group.insert(mesh.faces[fi].id.clone());
            if s > 0 {
                loops_group.insert(mesh.edge_key_from_indices(a, b));
            }
        }
    }

    mesh.groups
        .insert(format!("{op_id}.faces"), SelectionGroup::faces(faces_group));
    mesh.groups
        .insert(format!("{op_id}.loops"), SelectionGroup::edges(loops_group));
    Ok(())
}

fn order_edge_loop_verts(mesh: &PolyMesh, edges: &BTreeSet<EdgeKey>) -> Result<Vec<usize>, String> {
    let mut adj: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for ek in edges {
        let a = *mesh
            .vert_index
            .get(&ek.a)
            .ok_or_else(|| format!("undefined vert '{}'", ek.a))?;
        let b = *mesh
            .vert_index
            .get(&ek.b)
            .ok_or_else(|| format!("undefined vert '{}'", ek.b))?;
        adj.entry(a).or_default().push(b);
        adj.entry(b).or_default().push(a);
    }
    for (&v, nbrs) in &adj {
        if nbrs.len() != 2 {
            return Err(format!(
                "bridge input is not a single closed edge loop (vertex '{}' has degree {})",
                mesh.verts[v].id,
                nbrs.len()
            ));
        }
    }
    let start = *adj.keys().next().unwrap();
    let mut ordered = vec![start];
    let mut prev = start;
    let mut cur = adj[&start][0];
    while cur != start {
        ordered.push(cur);
        let next = if adj[&cur][0] == prev {
            adj[&cur][1]
        } else {
            adj[&cur][0]
        };
        prev = cur;
        cur = next;
        if ordered.len() > adj.len() + 1 {
            return Err("bridge input contains disconnected loops".to_string());
        }
    }
    if ordered.len() != adj.len() {
        return Err("bridge input contains multiple disconnected edge loops".to_string());
    }
    Ok(ordered)
}

// ============================================================================
// WELD / MERGE
// ============================================================================

pub fn apply_weld(
    mesh: &mut PolyMesh,
    op_id: &str,
    sel_expr: &SelExpr,
    distance: f64,
    mode: &WeldMode,
    _span: &Span,
) -> Result<(), String> {
    let sel = eval_selection(mesh, sel_expr, SelDomain::Verts)?;
    let sel_verts: Vec<usize> = sel.to_vert_indices(mesh).into_iter().collect();
    if sel_verts.len() < 2 {
        return Ok(());
    }

    // Build union-find over selected vertices
    let mut parent: Vec<usize> = (0..mesh.verts.len()).collect();
    let find = |p: &mut [usize], mut x: usize| -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    };

    match mode {
        WeldMode::ByDistance => {
            let d2 = distance * distance;
            for i in 0..sel_verts.len() {
                for j in (i + 1)..sel_verts.len() {
                    let a = sel_verts[i];
                    let b = sel_verts[j];
                    if mesh.verts[a].pos.dist_sq(mesh.verts[b].pos) <= d2 {
                        let ra = find(&mut parent, a);
                        let rb = find(&mut parent, b);
                        if ra != rb {
                            // Keep lexicographically smallest ID as root
                            if mesh.verts[ra].id <= mesh.verts[rb].id {
                                parent[rb] = ra;
                            } else {
                                parent[ra] = rb;
                            }
                        }
                    }
                }
            }
        }
        WeldMode::Center | WeldMode::First | WeldMode::Last | WeldMode::Target(_) => {
            let root = match mode {
                WeldMode::First => sel_verts[0],
                WeldMode::Last => *sel_verts.last().unwrap(),
                WeldMode::Target(tid) => mesh
                    .resolve_vert_ref(tid)
                    .ok_or_else(|| format!("undefined weld target vertex '{tid}'"))?,
                WeldMode::Center => *sel_verts
                    .iter()
                    .min_by(|&&a, &&b| mesh.verts[a].id.cmp(&mesh.verts[b].id))
                    .unwrap(),
                WeldMode::ByDistance => unreachable!(),
            };
            if matches!(mode, WeldMode::Center) {
                let avg = sel_verts
                    .iter()
                    .map(|&v| mesh.verts[v].pos)
                    .fold(Vec3::ZERO, |a, b| a + b)
                    / (sel_verts.len() as f64);
                mesh.verts[root].pos = avg.canon();
            }
            for &v in &sel_verts {
                parent[v] = root;
            }
        }
    }

    // Flatten roots & compute average positions for ByDistance clusters
    let mut clusters: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..mesh.verts.len() {
        let r = find(&mut parent, i);
        clusters.entry(r).or_default().push(i);
    }

    let mut welded_group = BTreeSet::new();
    if matches!(mode, WeldMode::ByDistance) {
        for (&r, members) in &clusters {
            if members.len() > 1 {
                let avg = members
                    .iter()
                    .map(|&v| mesh.verts[v].pos)
                    .fold(Vec3::ZERO, |a, b| a + b)
                    / (members.len() as f64);
                mesh.verts[r].pos = avg.canon();
                welded_group.insert(mesh.verts[r].id.clone());
            }
        }
    } else {
        for (&r, members) in &clusters {
            if members.len() > 1 {
                welded_group.insert(mesh.verts[r].id.clone());
            }
        }
    }

    // Remap face vertices and drop degenerate faces (< 3 unique vertices)
    let mut kept_faces = Vec::with_capacity(mesh.faces.len());
    for mut f in mesh.faces.drain(..) {
        let mut dedup = Vec::with_capacity(f.verts.len());
        for &vi in &f.verts {
            let r = find(&mut parent, vi);
            if dedup.last().copied() != Some(r) {
                dedup.push(r);
            }
        }
        if dedup.len() >= 2 && dedup.first() == dedup.last() {
            dedup.pop();
        }
        // Check all unique
        let unique_count: BTreeSet<usize> = dedup.iter().copied().collect();
        if dedup.len() >= 3 && unique_count.len() == dedup.len() {
            f.verts = dedup;
            kept_faces.push(f);
        }
    }
    mesh.faces = kept_faces;

    // Compact dropped merged vertices
    let mut remap = vec![0usize; mesh.verts.len()];
    let mut new_verts = Vec::new();
    for (i, v) in mesh.verts.drain(..).enumerate() {
        if find(&mut parent, i) == i {
            remap[i] = new_verts.len();
            new_verts.push(v);
        }
    }
    for i in 0..remap.len() {
        let r = find(&mut parent, i);
        remap[i] = remap[r];
    }
    mesh.verts = new_verts;
    for f in &mut mesh.faces {
        for vi in &mut f.verts {
            *vi = remap[*vi];
        }
    }
    mesh.rebuild_indices();
    mesh.groups.insert(
        format!("{op_id}.welded"),
        SelectionGroup::verts(welded_group),
    );
    Ok(())
}
