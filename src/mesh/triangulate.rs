//! Quality-aware quad triangulation (shorter diagonal with non-folding / minimum-angle safeguard).

use crate::math::{EPS, Vec3};
use crate::mesh::PolyMesh;

/// Split a triangle or quad face into 1 or 2 triangles of corner indices `(c0, c1, c2)` in `[0..n)`.
pub fn triangulate_face_corners(mesh: &PolyMesh, fi: usize) -> Vec<[usize; 3]> {
    let f = &mesh.faces[fi];
    if f.verts.len() == 3 {
        return vec![[0, 1, 2]];
    }
    let p0 = mesh.verts[f.verts[0]].pos;
    let p1 = mesh.verts[f.verts[1]].pos;
    let p2 = mesh.verts[f.verts[2]].pos;
    let p3 = mesh.verts[f.verts[3]].pos;

    let face_n = mesh.face_normal(fi);

    // Split A: diagonal 0-2 -> (0,1,2), (0,2,3)
    // Split B: diagonal 1-3 -> (0,1,3), (1,2,3)
    let n_a0 = (p1 - p0).cross(p2 - p0);
    let n_a1 = (p2 - p0).cross(p3 - p0);
    let a_valid = n_a0.dot(face_n) >= -EPS && n_a1.dot(face_n) >= -EPS;

    let n_b0 = (p1 - p0).cross(p3 - p0);
    let n_b1 = (p2 - p1).cross(p3 - p1);
    let b_valid = n_b0.dot(face_n) >= -EPS && n_b1.dot(face_n) >= -EPS;

    let choose_a = match (a_valid, b_valid) {
        (true, false) => true,
        (false, true) => false,
        _ => {
            let d02 = p0.dist_sq(p2);
            let d13 = p1.dist_sq(p3);
            if (d02 - d13).abs() > 1e-9 {
                d02 <= d13
            } else {
                // Tie-break by better minimum triangle quality
                let qa = tri_quality(p0, p1, p2).min(tri_quality(p0, p2, p3));
                let qb = tri_quality(p0, p1, p3).min(tri_quality(p1, p2, p3));
                qa >= qb
            }
        }
    };

    if choose_a {
        vec![[0, 1, 2], [0, 2, 3]]
    } else {
        vec![[0, 1, 3], [1, 2, 3]]
    }
}

fn tri_quality(a: Vec3, b: Vec3, c: Vec3) -> f64 {
    let ab = (b - a).len();
    let bc = (c - b).len();
    let ca = (a - c).len();
    let denom = ab * ab + bc * bc + ca * ca;
    if denom < EPS {
        return 0.0;
    }
    let area2 = (b - a).cross(c - a).len();
    area2 / denom
}
