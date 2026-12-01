//! Mirror operation: mirrors a mesh across an axis plane, welds seam vertices,
//! drops coplanar faces on the mirror plane, flips mirrored winding, and tags auto-groups.

use std::collections::{BTreeMap, BTreeSet};

use crate::dsl::{AxisPlane, Span};
use crate::math::Vec3;
use crate::mesh::{EdgeKey, Origin, PolyMesh, SelectionGroup};

pub fn apply_mirror(
    mesh: &mut PolyMesh,
    op_id: &str,
    plane: AxisPlane,
    offset: f64,
    weld_tol: f64,
    span: &Span,
) -> Result<(), String> {
    let axis_coord = |p: Vec3| -> f64 {
        match plane {
            AxisPlane::X => p.x,
            AxisPlane::Y => p.y,
            AxisPlane::Z => p.z,
        }
    };
    let mirror_pos = |p: Vec3| -> Vec3 {
        match plane {
            AxisPlane::X => Vec3::new(2.0 * offset - p.x, p.y, p.z),
            AxisPlane::Y => Vec3::new(p.x, 2.0 * offset - p.y, p.z),
            AxisPlane::Z => Vec3::new(p.x, p.y, 2.0 * offset - p.z),
        }
    };
    let snap_pos = |p: Vec3| -> Vec3 {
        match plane {
            AxisPlane::X => Vec3::new(offset, p.y, p.z),
            AxisPlane::Y => Vec3::new(p.x, offset, p.z),
            AxisPlane::Z => Vec3::new(p.x, p.y, offset),
        }
    };

    let orig_vert_count = mesh.verts.len();
    let orig_face_count = mesh.faces.len();

    // Remove any faces lying completely on the mirror plane (interior cap left by author).
    let mut coplanar_faces = BTreeSet::new();
    for (fi, f) in mesh.faces.iter().enumerate() {
        if f.verts
            .iter()
            .all(|&vi| (axis_coord(mesh.verts[vi].pos) - offset).abs() <= weld_tol)
        {
            coplanar_faces.insert(fi);
        }
    }

    // Identify seam vertices and map original vertex -> mirrored vertex index.
    let mut mirror_map: Vec<usize> = vec![0; orig_vert_count];
    let mut seam_verts: BTreeSet<String> = BTreeSet::new();

    for vi in 0..orig_vert_count {
        let pos = mesh.verts[vi].pos;
        if (axis_coord(pos) - offset).abs() <= weld_tol {
            // Snap exactly to mirror plane and reuse the vertex (welded seam).
            mesh.verts[vi].pos = snap_pos(pos).canon();
            mirror_map[vi] = vi;
            seam_verts.insert(mesh.verts[vi].id.clone());
        } else {
            let orig_id = mesh.verts[vi].id.clone();
            let orig_crease = mesh.verts[vi].crease;
            let mpos = mirror_pos(pos);
            let mid = format!("{op_id}.m.{orig_id}");
            let mvi = mesh.add_vert_unique(
                mid,
                mpos,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![orig_id],
                },
            );
            mesh.verts[mvi].crease = orig_crease;
            mirror_map[vi] = mvi;
        }
    }

    // Mirror faces (reversed winding so CCW outward orientation is preserved).
    let mut mirrored_faces: BTreeSet<String> = BTreeSet::new();
    for fi in 0..orig_face_count {
        if coplanar_faces.contains(&fi) {
            continue;
        }
        let orig_f = mesh.faces[fi].clone();
        let mut mverts: Vec<usize> = orig_f.verts.iter().map(|&vi| mirror_map[vi]).collect();
        mverts.reverse();
        let mfid = format!("{op_id}.m.{}", orig_f.id);
        let new_fi = mesh.add_face_unique(
            mfid,
            mverts,
            Origin {
                op_id: Some(op_id.to_string()),
                span: span.clone(),
                parents: vec![orig_f.id],
            },
            orig_f.strength,
        );
        mirrored_faces.insert(mesh.faces[new_fi].id.clone());
    }

    // Drop coplanar faces on the mirror plane if any were present.
    if !coplanar_faces.is_empty() {
        let mut new_faces = Vec::with_capacity(mesh.faces.len() - coplanar_faces.len());
        for (fi, f) in mesh.faces.drain(..).enumerate() {
            if !coplanar_faces.contains(&fi) {
                new_faces.push(f);
            }
        }
        mesh.faces = new_faces;
        mesh.rebuild_indices();
    }

    // Mirror hard/smooth edges and creases.
    let map_edge = |ek: &EdgeKey, mesh: &PolyMesh| -> Option<EdgeKey> {
        let a = *mesh.vert_index.get(&ek.a)?;
        let b = *mesh.vert_index.get(&ek.b)?;
        if a < mirror_map.len() && b < mirror_map.len() {
            Some(mesh.edge_key_from_indices(mirror_map[a], mirror_map[b]))
        } else {
            None
        }
    };

    let new_hard: Vec<EdgeKey> = mesh
        .hard_edges
        .iter()
        .filter_map(|ek| map_edge(ek, mesh))
        .collect();
    mesh.hard_edges.extend(new_hard);

    let new_smooth: Vec<EdgeKey> = mesh
        .smooth_edges
        .iter()
        .filter_map(|ek| map_edge(ek, mesh))
        .collect();
    mesh.smooth_edges.extend(new_smooth);

    let new_creases: BTreeMap<EdgeKey, f64> = mesh
        .edge_creases
        .iter()
        .filter_map(|(ek, &w)| map_edge(ek, mesh).map(|mk| (mk, w)))
        .collect();
    mesh.edge_creases.extend(new_creases);

    // Collect seam edges (edges whose both endpoints lie on the mirror plane).
    let mut seam_edges: BTreeSet<EdgeKey> = BTreeSet::new();
    for ek in mesh.edge_adjacency().into_keys() {
        if seam_verts.contains(&ek.a) && seam_verts.contains(&ek.b) {
            seam_edges.insert(ek);
        }
    }

    mesh.groups.insert(
        format!("{op_id}.mirrored"),
        SelectionGroup::faces(mirrored_faces),
    );
    mesh.groups
        .insert(format!("{op_id}.seam"), SelectionGroup::edges(seam_edges));
    mesh.groups.insert(
        format!("{op_id}.seam_verts"),
        SelectionGroup::verts(seam_verts),
    );

    Ok(())
}
