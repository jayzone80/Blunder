//! Catmull-Clark subdivision with semi-sharp edge and vertex creases
//! (DeRose-Kass-Truong / OpenSubdiv crease rules).

use std::collections::{BTreeMap, BTreeSet};

use crate::dsl::{Span, SubdivBoundary};
use crate::math::Vec3;
use crate::mesh::{EdgeKey, Origin, PolyMesh, SelectionGroup};

pub fn apply_subdivide(
    mesh: &mut PolyMesh,
    op_id: &str,
    levels: usize,
    boundary: SubdivBoundary,
    span: &Span,
) -> Result<(), String> {
    if levels == 0 {
        return Ok(());
    }
    for lvl in 0..levels {
        subdivide_once(mesh, op_id, lvl, boundary, span);
    }
    let all_faces: BTreeSet<String> = mesh.faces.iter().map(|f| f.id.clone()).collect();
    mesh.groups
        .insert(format!("{op_id}.faces"), SelectionGroup::faces(all_faces));
    Ok(())
}

fn subdivide_once(
    mesh: &mut PolyMesh,
    op_id: &str,
    lvl: usize,
    boundary: SubdivBoundary,
    span: &Span,
) {
    let orig_verts = mesh.verts.clone();
    let orig_faces = mesh.faces.clone();
    let adj = mesh.edge_adjacency();
    let v2f = mesh.vert_to_faces();
    let orig_hard = mesh.hard_edges.clone();
    let orig_smooth = mesh.smooth_edges.clone();
    let orig_creases = mesh.edge_creases.clone();

    let n_v = orig_verts.len();
    let n_f = orig_faces.len();

    // 1. Face points: centroid of each original face
    let mut face_pts: Vec<Vec3> = Vec::with_capacity(n_f);
    for fi in 0..n_f {
        face_pts.push(mesh.face_centroid(fi));
    }

    // 2. Edge points (with semi-sharp crease interpolation)
    let mut edge_pts: BTreeMap<EdgeKey, Vec3> = BTreeMap::new();
    let mut edge_mid_pts: BTreeMap<EdgeKey, Vec3> = BTreeMap::new();
    for (ek, inc) in &adj {
        let va = mesh.vert_index[&ek.a];
        let vb = mesh.vert_index[&ek.b];
        let mid = (orig_verts[va].pos + orig_verts[vb].pos) * 0.5;
        edge_mid_pts.insert(ek.clone(), mid);

        let crease = orig_creases.get(ek).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        let is_boundary = inc.len() == 1;
        let smooth_pt = if is_boundary || inc.len() != 2 {
            mid
        } else {
            (orig_verts[va].pos + orig_verts[vb].pos + face_pts[inc[0].0] + face_pts[inc[1].0])
                * 0.25
        };

        let ep = if is_boundary || crease >= 1.0 {
            mid
        } else if crease > 0.0 {
            smooth_pt.lerp(mid, crease)
        } else {
            smooth_pt
        };
        edge_pts.insert(ek.clone(), ep.canon());
    }

    // 3. Updated original vertex positions (Catmull-Clark + boundary + crease rules)
    let mut new_vert_pos = vec![Vec3::ZERO; n_v];
    let mut vert_edges: Vec<Vec<(EdgeKey, usize)>> = vec![Vec::new(); n_v];
    for ek in adj.keys() {
        let a = mesh.vert_index[&ek.a];
        let b = mesh.vert_index[&ek.b];
        vert_edges[a].push((ek.clone(), b));
        vert_edges[b].push((ek.clone(), a));
    }

    for vi in 0..n_v {
        let p = orig_verts[vi].pos;
        let inc_faces = &v2f[vi];
        if inc_faces.is_empty() {
            new_vert_pos[vi] = p;
            continue;
        }
        let v_crease = orig_verts[vi].crease.clamp(0.0, 1.0);

        // Identify boundary edges and sharp/creased edges touching `vi`
        let boundary_nbrs: Vec<usize> = vert_edges[vi]
            .iter()
            .filter(|(ek, _)| adj[ek].len() == 1)
            .map(|(_, nb)| *nb)
            .collect();

        let crease_nbrs: Vec<(usize, f64)> = vert_edges[vi]
            .iter()
            .filter_map(|(ek, nb)| {
                let w = orig_creases.get(ek).copied().unwrap_or(0.0);
                if w > 0.0 { Some((*nb, w)) } else { None }
            })
            .collect();

        if !boundary_nbrs.is_empty() {
            let is_corner = boundary_nbrs.len() != 2
                || (matches!(boundary, SubdivBoundary::KeepCorners) && inc_faces.len() == 1)
                || v_crease >= 1.0;
            if is_corner {
                new_vert_pos[vi] = p;
            } else {
                let smooth_b =
                    (orig_verts[boundary_nbrs[0]].pos + orig_verts[boundary_nbrs[1]].pos) * 0.125
                        + p * 0.75;
                new_vert_pos[vi] = smooth_b.lerp(p, v_crease).canon();
            }
            continue;
        }

        // Standard interior Catmull-Clark smooth point
        let n = vert_edges[vi].len() as f64;
        let f_avg = inc_faces
            .iter()
            .map(|&fi| face_pts[fi])
            .fold(Vec3::ZERO, |a, b| a + b)
            / (inc_faces.len() as f64);
        let r_avg = vert_edges[vi]
            .iter()
            .map(|(ek, _)| edge_mid_pts[ek])
            .fold(Vec3::ZERO, |a, b| a + b)
            / n;
        let smooth_p = (f_avg + r_avg * 2.0 + p * (n - 3.0)) / n;

        // Semi-sharp crease rule:
        // - >= 3 incident creased edges (or vertex crease >= 1.0): corner (stays at `p`, blended by avg crease)
        // - 2 incident creased edges: crease curve rule `1/8*(nbr0 + nbr1) + 3/4*p`, blended by avg crease
        // - <= 1 incident creased edge (dart): smooth_p blended toward `p` by vertex crease
        let final_p = if v_crease >= 1.0 {
            p
        } else if crease_nbrs.len() >= 3 {
            let avg_w = (crease_nbrs.iter().map(|c| c.1).sum::<f64>()
                / (crease_nbrs.len() as f64))
                .max(v_crease)
                .clamp(0.0, 1.0);
            smooth_p.lerp(p, avg_w)
        } else if crease_nbrs.len() == 2 {
            let avg_w = ((crease_nbrs[0].1 + crease_nbrs[1].1) * 0.5).clamp(0.0, 1.0);
            let crease_p =
                (orig_verts[crease_nbrs[0].0].pos + orig_verts[crease_nbrs[1].0].pos) * 0.125
                    + p * 0.75;
            smooth_p.lerp(crease_p, avg_w).lerp(p, v_crease)
        } else {
            smooth_p.lerp(p, v_crease)
        };
        new_vert_pos[vi] = final_p.canon();
    }

    // 4. Rebuild mesh with updated original verts, face verts, and edge verts
    let mut next_mesh = PolyMesh::new(
        mesh.name.clone(),
        mesh.topology,
        mesh.material.clone(),
        mesh.shading.clone(),
    );
    next_mesh.local_origin = mesh.local_origin;
    next_mesh.local_axes = mesh.local_axes;

    for (vi, ov) in orig_verts.iter().enumerate() {
        let nvi = next_mesh
            .add_vert(ov.id.clone(), new_vert_pos[vi], ov.origin.clone())
            .unwrap();
        // Semi-sharp vertex crease decays linearly per level if < 1.0
        next_mesh.verts[nvi].crease = if ov.crease >= 1.0 {
            1.0
        } else {
            (ov.crease - 0.5).max(0.0)
        };
    }

    let mut face_vert_idx = Vec::with_capacity(n_f);
    for (fi, of) in orig_faces.iter().enumerate() {
        let id = if lvl == 0 {
            format!("{op_id}.fm.{}", of.id)
        } else {
            format!("{}.fm", of.id)
        };
        let vi = next_mesh.add_vert_unique(
            id,
            face_pts[fi],
            Origin {
                op_id: Some(op_id.to_string()),
                span: span.clone(),
                parents: vec![of.id.clone()],
            },
        );
        face_vert_idx.push(vi);
    }

    let mut edge_vert_idx: BTreeMap<EdgeKey, usize> = BTreeMap::new();
    for (ek, &ep) in &edge_pts {
        let id = format!("{op_id}.em.{}__{}", ek.a, ek.b);
        let vi = next_mesh.add_vert_unique(
            id,
            ep,
            Origin {
                op_id: Some(op_id.to_string()),
                span: span.clone(),
                parents: vec![ek.a.clone(), ek.b.clone()],
            },
        );
        edge_vert_idx.insert(ek.clone(), vi);

        // Propagate hard/smooth/crease attributes to the two child half-edges!
        let a_idx = next_mesh.vert_index[&ek.a];
        let b_idx = next_mesh.vert_index[&ek.b];
        let child_a = next_mesh.edge_key_from_indices(a_idx, vi);
        let child_b = next_mesh.edge_key_from_indices(vi, b_idx);

        if orig_hard.contains(ek) {
            next_mesh.hard_edges.insert(child_a.clone());
            next_mesh.hard_edges.insert(child_b.clone());
        }
        if orig_smooth.contains(ek) {
            next_mesh.smooth_edges.insert(child_a.clone());
            next_mesh.smooth_edges.insert(child_b.clone());
        }
        if let Some(&w) = orig_creases.get(ek) {
            let next_w = if w >= 1.0 { 1.0 } else { (w - 0.5).max(0.0) };
            if next_w > 0.0 {
                next_mesh.edge_creases.insert(child_a, next_w);
                next_mesh.edge_creases.insert(child_b, next_w);
            }
        }
    }

    // 5. Emit `nv` child quads for each original face (tris become 3 quads, quads become 4 quads!)
    for (fi, of) in orig_faces.iter().enumerate() {
        let nv = of.verts.len();
        let fv = face_vert_idx[fi];
        for ci in 0..nv {
            let v_curr = of.verts[ci];
            let v_next = of.verts[(ci + 1) % nv];
            let v_prev = of.verts[(ci + nv - 1) % nv];
            let e_next = EdgeKey::new(&orig_verts[v_curr].id, &orig_verts[v_next].id);
            let e_prev = EdgeKey::new(&orig_verts[v_prev].id, &orig_verts[v_curr].id);
            let ev_next = edge_vert_idx[&e_next];
            let ev_prev = edge_vert_idx[&e_prev];

            let child_id = if lvl == 0 {
                format!("{op_id}.{}.c{ci}", of.id)
            } else {
                format!("{}.c{ci}", of.id)
            };
            next_mesh.add_face_unique(
                child_id,
                vec![v_curr, ev_next, fv, ev_prev],
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![of.id.clone()],
                },
                of.strength,
            );
        }
    }

    // Preserve user groups mapped to child faces where appropriate
    next_mesh.groups = mesh.groups.clone();
    *mesh = next_mesh;
}
