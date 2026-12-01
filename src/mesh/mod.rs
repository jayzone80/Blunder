//! Polygon mesh (triangles and quads only) with stable string IDs and full provenance.

pub mod id;
pub mod normals;
pub mod select;
pub mod triangulate;

use std::collections::{BTreeMap, BTreeSet};

use crate::dsl::{FaceStrength, SelDomain, ShadingConfig, Span, TopologyIntent};
use crate::math::{Aabb, EPS, Sha256, Vec3, canon_f64};
pub use id::{EdgeKey, FaceCornerRef, parse_face_corner_ref};

#[derive(Debug, Clone, Default)]
pub struct Origin {
    pub op_id: Option<String>,
    pub span: Span,
    pub parents: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Vert {
    pub id: String,
    pub pos: Vec3,
    pub origin: Origin,
    pub crease: f64,
}

#[derive(Debug, Clone)]
pub struct Face {
    pub id: String,
    pub verts: Vec<usize>, // length 3 or 4, CCW winding
    pub origin: Origin,
    pub strength: FaceStrength,
}

#[derive(Debug, Clone)]
pub struct SelectionGroup {
    pub domain: SelDomain,
    pub verts: BTreeSet<String>,
    pub edges: BTreeSet<EdgeKey>,
    pub faces: BTreeSet<String>,
}

impl SelectionGroup {
    pub fn verts(verts: BTreeSet<String>) -> Self {
        Self {
            domain: SelDomain::Verts,
            verts,
            edges: BTreeSet::new(),
            faces: BTreeSet::new(),
        }
    }
    pub fn edges(edges: BTreeSet<EdgeKey>) -> Self {
        Self {
            domain: SelDomain::Edges,
            verts: BTreeSet::new(),
            edges,
            faces: BTreeSet::new(),
        }
    }
    pub fn faces(faces: BTreeSet<String>) -> Self {
        Self {
            domain: SelDomain::Faces,
            verts: BTreeSet::new(),
            edges: BTreeSet::new(),
            faces,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PolyMesh {
    pub name: String,
    pub topology: TopologyIntent,
    pub material: Option<String>,
    pub shading: ShadingConfig,
    pub verts: Vec<Vert>,
    pub faces: Vec<Face>,
    pub vert_index: BTreeMap<String, usize>,
    pub face_index: BTreeMap<String, usize>,
    pub hard_edges: BTreeSet<EdgeKey>,
    pub smooth_edges: BTreeSet<EdgeKey>,
    pub edge_creases: BTreeMap<EdgeKey, f64>,
    pub groups: BTreeMap<String, SelectionGroup>,
    pub local_origin: Vec3,
    pub local_axes: [Vec3; 3],
}

impl PolyMesh {
    pub fn new(
        name: impl Into<String>,
        topology: TopologyIntent,
        material: Option<String>,
        shading: ShadingConfig,
    ) -> Self {
        Self {
            name: name.into(),
            topology,
            material,
            shading,
            verts: Vec::new(),
            faces: Vec::new(),
            vert_index: BTreeMap::new(),
            face_index: BTreeMap::new(),
            hard_edges: BTreeSet::new(),
            smooth_edges: BTreeSet::new(),
            edge_creases: BTreeMap::new(),
            groups: BTreeMap::new(),
            local_origin: Vec3::ZERO,
            local_axes: [Vec3::X, Vec3::Y, Vec3::Z],
        }
    }

    pub fn add_vert(&mut self, id: impl Into<String>, pos: Vec3, origin: Origin) -> Result<usize, String> {
        let id = id.into();
        if self.vert_index.contains_key(&id) {
            return Err(format!("duplicate vertex id '{id}' in submesh '{}'", self.name));
        }
        let idx = self.verts.len();
        self.vert_index.insert(id.clone(), idx);
        self.verts.push(Vert {
            id,
            pos: pos.canon(),
            origin,
            crease: 0.0,
        });
        Ok(idx)
    }

    pub fn add_vert_unique(&mut self, base_id: impl Into<String>, pos: Vec3, origin: Origin) -> usize {
        let base = base_id.into();
        let mut id = base.clone();
        let mut suffix = 1usize;
        while self.vert_index.contains_key(&id) {
            id = format!("{base}_{suffix}");
            suffix += 1;
        }
        let idx = self.verts.len();
        self.vert_index.insert(id.clone(), idx);
        self.verts.push(Vert {
            id,
            pos: pos.canon(),
            origin,
            crease: 0.0,
        });
        idx
    }

    pub fn add_face(
        &mut self,
        id: impl Into<String>,
        verts: Vec<usize>,
        origin: Origin,
        strength: FaceStrength,
    ) -> Result<usize, String> {
        let id = id.into();
        if verts.len() != 3 && verts.len() != 4 {
            return Err(format!(
                "face '{id}' has {} vertices; only tris and quads are supported",
                verts.len()
            ));
        }
        if self.face_index.contains_key(&id) {
            return Err(format!("duplicate face id '{id}' in submesh '{}'", self.name));
        }
        let idx = self.faces.len();
        self.face_index.insert(id.clone(), idx);
        self.faces.push(Face {
            id,
            verts,
            origin,
            strength,
        });
        Ok(idx)
    }

    pub fn add_face_unique(
        &mut self,
        base_id: impl Into<String>,
        verts: Vec<usize>,
        origin: Origin,
        strength: FaceStrength,
    ) -> usize {
        let base = base_id.into();
        let mut id = base.clone();
        let mut suffix = 1usize;
        while self.face_index.contains_key(&id) {
            id = format!("{base}_{suffix}");
            suffix += 1;
        }
        let idx = self.faces.len();
        self.face_index.insert(id.clone(), idx);
        self.faces.push(Face {
            id,
            verts,
            origin,
            strength,
        });
        idx
    }

    pub fn rebuild_indices(&mut self) {
        self.vert_index.clear();
        for (i, v) in self.verts.iter().enumerate() {
            self.vert_index.insert(v.id.clone(), i);
        }
        self.face_index.clear();
        for (i, f) in self.faces.iter().enumerate() {
            self.face_index.insert(f.id.clone(), i);
        }
    }

    pub fn edge_key_from_indices(&self, a: usize, b: usize) -> EdgeKey {
        EdgeKey::new(&self.verts[a].id, &self.verts[b].id)
    }

    pub fn face_edges(&self, fi: usize) -> Vec<(usize, usize, EdgeKey)> {
        let f = &self.faces[fi];
        let n = f.verts.len();
        (0..n)
            .map(|k| {
                let va = f.verts[k];
                let vb = f.verts[(k + 1) % n];
                (va, vb, self.edge_key_from_indices(va, vb))
            })
            .collect()
    }

    /// Map each canonical EdgeKey to all incident `(face_idx, corner_idx, va, vb)`.
    pub fn edge_adjacency(&self) -> BTreeMap<EdgeKey, Vec<(usize, usize, usize, usize)>> {
        let mut map: BTreeMap<EdgeKey, Vec<(usize, usize, usize, usize)>> = BTreeMap::new();
        for (fi, f) in self.faces.iter().enumerate() {
            let n = f.verts.len();
            for k in 0..n {
                let va = f.verts[k];
                let vb = f.verts[(k + 1) % n];
                let key = self.edge_key_from_indices(va, vb);
                map.entry(key).or_default().push((fi, k, va, vb));
            }
        }
        map
    }

    pub fn vert_to_faces(&self) -> Vec<Vec<usize>> {
        let mut v2f = vec![Vec::new(); self.verts.len()];
        for (fi, f) in self.faces.iter().enumerate() {
            for &vi in &f.verts {
                v2f[vi].push(fi);
            }
        }
        v2f
    }

    pub fn vert_neighbors(&self) -> Vec<BTreeSet<usize>> {
        let mut adj = vec![BTreeSet::new(); self.verts.len()];
        for f in &self.faces {
            let n = f.verts.len();
            for k in 0..n {
                let a = f.verts[k];
                let b = f.verts[(k + 1) % n];
                adj[a].insert(b);
                adj[b].insert(a);
            }
        }
        adj
    }

    /// Newell's method normal (unnormalized area*2 vector for planar polygons).
    pub fn face_normal_raw(&self, fi: usize) -> Vec3 {
        let f = &self.faces[fi];
        let n = f.verts.len();
        let mut normal = Vec3::ZERO;
        for i in 0..n {
            let cur = self.verts[f.verts[i]].pos;
            let next = self.verts[f.verts[(i + 1) % n]].pos;
            normal.x += (cur.y - next.y) * (cur.z + next.z);
            normal.y += (cur.z - next.z) * (cur.x + next.x);
            normal.z += (cur.x - next.x) * (cur.y + next.y);
        }
        normal
    }

    pub fn face_normal(&self, fi: usize) -> Vec3 {
        self.face_normal_raw(fi).normalized()
    }

    pub fn face_area(&self, fi: usize) -> f64 {
        let f = &self.faces[fi];
        if f.verts.len() == 3 {
            let a = self.verts[f.verts[0]].pos;
            let b = self.verts[f.verts[1]].pos;
            let c = self.verts[f.verts[2]].pos;
            (b - a).cross(c - a).len() * 0.5
        } else {
            let a = self.verts[f.verts[0]].pos;
            let b = self.verts[f.verts[1]].pos;
            let c = self.verts[f.verts[2]].pos;
            let d = self.verts[f.verts[3]].pos;
            ((b - a).cross(c - a).len() + (c - a).cross(d - a).len()) * 0.5
        }
    }

    pub fn face_centroid(&self, fi: usize) -> Vec3 {
        let f = &self.faces[fi];
        let mut sum = Vec3::ZERO;
        for &vi in &f.verts {
            sum += self.verts[vi].pos;
        }
        sum / (f.verts.len() as f64)
    }

    pub fn face_corner_angle(&self, fi: usize, corner: usize) -> f64 {
        let f = &self.faces[fi];
        let n = f.verts.len();
        let prev = self.verts[f.verts[(corner + n - 1) % n]].pos;
        let curr = self.verts[f.verts[corner]].pos;
        let next = self.verts[f.verts[(corner + 1) % n]].pos;
        (prev - curr).angle_between(next - curr)
    }

    pub fn edge_dihedral_angle(
        &self,
        key: &EdgeKey,
        adj: &BTreeMap<EdgeKey, Vec<(usize, usize, usize, usize)>>,
    ) -> Option<f64> {
        let inc = adj.get(key)?;
        if inc.len() != 2 {
            return None;
        }
        let n0 = self.face_normal(inc[0].0);
        let n1 = self.face_normal(inc[1].0);
        if n0.len_sq() < EPS || n1.len_sq() < EPS {
            return None;
        }
        Some(n0.angle_between(n1))
    }

    pub fn aabb(&self) -> Aabb {
        Aabb::from_points(self.verts.iter().map(|v| v.pos))
    }

    pub fn resolve_vert_ref(&self, s: &str) -> Option<usize> {
        if let Some(&idx) = self.vert_index.get(s) {
            return Some(idx);
        }
        match parse_face_corner_ref(s) {
            FaceCornerRef::Vertex { face_id, corner } => {
                let &fi = self.face_index.get(face_id)?;
                self.faces[fi].verts.get(corner).copied()
            }
            _ => None,
        }
    }

    pub fn resolve_edge_ref(&self, s: &str) -> Option<EdgeKey> {
        match parse_face_corner_ref(s) {
            FaceCornerRef::Edge { face_id, edge } => {
                let &fi = self.face_index.get(face_id)?;
                let f = &self.faces[fi];
                if edge >= f.verts.len() {
                    return None;
                }
                let va = f.verts[edge];
                let vb = f.verts[(edge + 1) % f.verts.len()];
                Some(self.edge_key_from_indices(va, vb))
            }
            _ => None,
        }
    }

    pub fn is_edge_hard(
        &self,
        key: &EdgeKey,
        adj: &BTreeMap<EdgeKey, Vec<(usize, usize, usize, usize)>>,
    ) -> bool {
        if matches!(self.shading.normals, crate::dsl::NormalMode::Flat) {
            return true;
        }
        if self.hard_edges.contains(key) {
            return true;
        }
        if self.smooth_edges.contains(key) {
            return false;
        }
        if let Some(auto_deg) = self.shading.auto_smooth_deg
            && let Some(angle) = self.edge_dihedral_angle(key, adj)
        {
            return angle.to_degrees() >= auto_deg;
        }
        false
    }

    /// Compute a canonical SHA-256 hash of this submesh's geometry and shading metadata.
    pub fn update_hash(&self, h: &mut Sha256) {
        h.update_str(&self.name);
        h.update(&(self.verts.len() as u64).to_le_bytes());
        for v in &self.verts {
            h.update_str(&v.id);
            h.update_f64(canon_f64(v.pos.x));
            h.update_f64(canon_f64(v.pos.y));
            h.update_f64(canon_f64(v.pos.z));
            h.update_f64(canon_f64(v.crease));
        }
        h.update(&(self.faces.len() as u64).to_le_bytes());
        for f in &self.faces {
            h.update_str(&f.id);
            h.update(&[f.strength as u8]);
            h.update(&(f.verts.len() as u64).to_le_bytes());
            for &vi in &f.verts {
                h.update_str(&self.verts[vi].id);
            }
        }
        for e in &self.hard_edges {
            h.update_str(&e.a);
            h.update_str(&e.b);
        }
        for (e, &w) in &self.edge_creases {
            h.update_str(&e.a);
            h.update_str(&e.b);
            h.update_f64(canon_f64(w));
        }
    }
}
