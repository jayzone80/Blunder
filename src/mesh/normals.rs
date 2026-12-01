//! Shading, smoothing groups, weighted normals (area / angle / area*angle + face strength),
//! and deterministic vertex splitting for rendering and glTF export.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::dsl::{FaceStrength, NormalMode, NormalWeight};
use crate::math::{EPS, Vec3};
use crate::mesh::PolyMesh;
use crate::mesh::triangulate::triangulate_face_corners;

/// Render/export-ready triangulated mesh with split vertices and custom normals.
#[derive(Debug, Clone)]
pub struct RenderMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// Original `PolyMesh` vertex index for each split vertex.
    pub source_vert: Vec<usize>,
    /// Triangulated index list; each triangle records `[v0, v1, v2]`.
    pub triangles: Vec<[u32; 3]>,
    /// Original `PolyMesh` face index for each triangle (1:1 with `triangles`).
    pub tri_face: Vec<usize>,
    /// Corner normal for every `(face_idx, corner_idx)` in the original `PolyMesh`.
    pub face_corner_normals: Vec<Vec<Vec3>>,
}

/// Compute smoothing fans, weighted normals, and split vertices for `mesh`.
pub fn build_render_mesh(mesh: &PolyMesh) -> RenderMesh {
    let adj = mesh.edge_adjacency();
    let v2f = mesh.vert_to_faces();

    let face_normals: Vec<Vec3> = (0..mesh.faces.len())
        .map(|fi| mesh.face_normal(fi))
        .collect();
    let face_areas: Vec<f64> = (0..mesh.faces.len())
        .map(|fi| mesh.face_area(fi))
        .collect();

    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut source_vert = Vec::new();

    // Map `(face_idx, corner_idx) -> split vertex index`
    let mut corner_split_vid: Vec<Vec<u32>> = mesh
        .faces
        .iter()
        .map(|f| vec![0u32; f.verts.len()])
        .collect();
    let mut face_corner_normals: Vec<Vec<Vec3>> = mesh
        .faces
        .iter()
        .map(|f| vec![Vec3::Y; f.verts.len()])
        .collect();

    for vi in 0..mesh.verts.len() {
        let inc_faces = &v2f[vi];
        if inc_faces.is_empty() {
            continue;
        }

        // Build adjacency between incident faces across NON-hard edges touching `vi`.
        let mut face_links: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &fi in inc_faces {
            face_links.entry(fi).or_default();
        }
        if !matches!(mesh.shading.normals, NormalMode::Flat) {
            for &fi in inc_faces {
                for (ea, eb, ek) in mesh.face_edges(fi) {
                    if ea != vi && eb != vi {
                        continue;
                    }
                    if mesh.is_edge_hard(&ek, &adj) {
                        continue;
                    }
                    if let Some(edge_inc) = adj.get(&ek) {
                        for &(other_fi, _, _, _) in edge_inc {
                            if other_fi != fi && face_links.contains_key(&other_fi) {
                                face_links.entry(fi).or_default().push(other_fi);
                            }
                        }
                    }
                }
            }
        }

        // Partition incident faces into smooth fans (connected components).
        let mut visited: BTreeSet<usize> = BTreeSet::new();
        for &seed_fi in inc_faces {
            if !visited.insert(seed_fi) {
                continue;
            }
            let mut fan = vec![seed_fi];
            let mut q = VecDeque::new();
            q.push_back(seed_fi);
            while let Some(cur) = q.pop_front() {
                if let Some(nbrs) = face_links.get(&cur) {
                    for &nf in nbrs {
                        if visited.insert(nf) {
                            fan.push(nf);
                            q.push_back(nf);
                        }
                    }
                }
            }
            fan.sort_unstable();

            let normal = compute_fan_normal(mesh, vi, &fan, &face_normals, &face_areas);
            let split_idx = positions.len() as u32;
            positions.push(mesh.verts[vi].pos);
            normals.push(normal);
            source_vert.push(vi);

            for &fi in &fan {
                for (ci, &fvi) in mesh.faces[fi].verts.iter().enumerate() {
                    if fvi == vi {
                        corner_split_vid[fi][ci] = split_idx;
                        face_corner_normals[fi][ci] = normal;
                    }
                }
            }
        }
    }

    let mut triangles = Vec::new();
    let mut tri_face = Vec::new();
    for (fi, cids) in corner_split_vid.iter().enumerate() {
        for tri in triangulate_face_corners(mesh, fi) {
            triangles.push([cids[tri[0]], cids[tri[1]], cids[tri[2]]]);
            tri_face.push(fi);
        }
    }

    RenderMesh {
        positions,
        normals,
        source_vert,
        triangles,
        tri_face,
        face_corner_normals,
    }
}

fn compute_fan_normal(
    mesh: &PolyMesh,
    vi: usize,
    fan: &[usize],
    face_normals: &[Vec3],
    face_areas: &[f64],
) -> Vec3 {
    if fan.len() == 1 || matches!(mesh.shading.normals, NormalMode::Flat) {
        return face_normals[fan[0]].try_normalized().unwrap_or(Vec3::Y);
    }

    // For weighted normals: strict face-strength priority (strong > medium > weak).
    let max_strength = if matches!(mesh.shading.normals, NormalMode::Weighted) {
        fan.iter()
            .map(|&fi| mesh.faces[fi].strength)
            .max()
            .unwrap_or(FaceStrength::Medium)
    } else {
        FaceStrength::Weak
    };

    let mut acc = Vec3::ZERO;
    for &fi in fan {
        if matches!(mesh.shading.normals, NormalMode::Weighted)
            && mesh.faces[fi].strength < max_strength
        {
            continue;
        }
        let n = face_normals[fi];
        if n.len_sq() < EPS {
            continue;
        }
        let w = match mesh.shading.normals {
            NormalMode::Flat => 1.0,
            NormalMode::Smooth => 1.0,
            NormalMode::Weighted => {
                let area = face_areas[fi].max(1e-12);
                let corner_idx = mesh.faces[fi]
                    .verts
                    .iter()
                    .position(|&v| v == vi)
                    .unwrap_or(0);
                let angle = mesh.face_corner_angle(fi, corner_idx).max(1e-6);
                match mesh.shading.weight {
                    NormalWeight::Area => area,
                    NormalWeight::Angle => angle,
                    NormalWeight::AreaAngle => area * angle,
                }
            }
        };
        acc += n * w;
    }

    if let Some(n) = acc.try_normalized() {
        return n;
    }
    // Fallback to unweighted average
    let mut fallback = Vec3::ZERO;
    for &fi in fan {
        fallback += face_normals[fi];
    }
    fallback.try_normalized().unwrap_or(Vec3::Y)
}
