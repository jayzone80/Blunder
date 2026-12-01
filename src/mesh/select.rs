//! Composable selection evaluator (IDs, groups, topological expansions, semantic queries, set algebra).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::dsl::{CmpOp, SelDomain, SelExpr, WherePred};
use crate::math::{Aabb, EPS};
use crate::mesh::{EdgeKey, FaceCornerRef, PolyMesh, parse_face_corner_ref};

#[derive(Debug, Clone)]
pub struct ResolvedSelection {
    pub domain: SelDomain,
    pub verts: BTreeSet<usize>,
    pub edges: BTreeSet<EdgeKey>,
    pub faces: BTreeSet<usize>,
}

impl ResolvedSelection {
    pub fn empty(domain: SelDomain) -> Self {
        Self {
            domain,
            verts: BTreeSet::new(),
            edges: BTreeSet::new(),
            faces: BTreeSet::new(),
        }
    }

    /// Convert any selection to the set of affected vertex indices.
    pub fn to_vert_indices(&self, mesh: &PolyMesh) -> BTreeSet<usize> {
        match self.domain {
            SelDomain::Verts => self.verts.clone(),
            SelDomain::Edges => {
                let mut out = BTreeSet::new();
                for e in &self.edges {
                    if let Some(&a) = mesh.vert_index.get(&e.a) {
                        out.insert(a);
                    }
                    if let Some(&b) = mesh.vert_index.get(&e.b) {
                        out.insert(b);
                    }
                }
                out
            }
            SelDomain::Faces => {
                let mut out = BTreeSet::new();
                for &fi in &self.faces {
                    for &vi in &mesh.faces[fi].verts {
                        out.insert(vi);
                    }
                }
                out
            }
        }
    }

    pub fn to_edge_keys(&self, mesh: &PolyMesh) -> BTreeSet<EdgeKey> {
        match self.domain {
            SelDomain::Edges => self.edges.clone(),
            SelDomain::Faces => {
                let mut out = BTreeSet::new();
                for &fi in &self.faces {
                    for (_, _, k) in mesh.face_edges(fi) {
                        out.insert(k);
                    }
                }
                out
            }
            SelDomain::Verts => {
                let mut out = BTreeSet::new();
                for (k, _) in mesh.edge_adjacency() {
                    if let (Some(&a), Some(&b)) = (mesh.vert_index.get(&k.a), mesh.vert_index.get(&k.b))
                        && self.verts.contains(&a)
                        && self.verts.contains(&b)
                    {
                        out.insert(k);
                    }
                }
                out
            }
        }
    }

    pub fn to_face_indices(&self, mesh: &PolyMesh) -> BTreeSet<usize> {
        match self.domain {
            SelDomain::Faces => self.faces.clone(),
            SelDomain::Edges => {
                let mut out = BTreeSet::new();
                for (fi, _) in mesh.faces.iter().enumerate() {
                    let edges = mesh.face_edges(fi);
                    if edges.iter().all(|(_, _, k)| self.edges.contains(k)) {
                        out.insert(fi);
                    }
                }
                out
            }
            SelDomain::Verts => {
                let mut out = BTreeSet::new();
                for (fi, f) in mesh.faces.iter().enumerate() {
                    if f.verts.iter().all(|vi| self.verts.contains(vi)) {
                        out.insert(fi);
                    }
                }
                out
            }
        }
    }

    pub fn cast(&self, domain: SelDomain, mesh: &PolyMesh) -> Self {
        match domain {
            SelDomain::Verts => Self {
                domain,
                verts: self.to_vert_indices(mesh),
                edges: BTreeSet::new(),
                faces: BTreeSet::new(),
            },
            SelDomain::Edges => Self {
                domain,
                verts: BTreeSet::new(),
                edges: self.to_edge_keys(mesh),
                faces: BTreeSet::new(),
            },
            SelDomain::Faces => Self {
                domain,
                verts: BTreeSet::new(),
                edges: BTreeSet::new(),
                faces: self.to_face_indices(mesh),
            },
        }
    }
}

pub fn eval_selection(
    mesh: &PolyMesh,
    expr: &SelExpr,
    default_domain: SelDomain,
) -> Result<ResolvedSelection, String> {
    match expr {
        SelExpr::All => match default_domain {
            SelDomain::Verts => Ok(ResolvedSelection {
                domain: SelDomain::Verts,
                verts: (0..mesh.verts.len()).collect(),
                edges: BTreeSet::new(),
                faces: BTreeSet::new(),
            }),
            SelDomain::Edges => Ok(ResolvedSelection {
                domain: SelDomain::Edges,
                verts: BTreeSet::new(),
                edges: mesh.edge_adjacency().into_keys().collect(),
                faces: BTreeSet::new(),
            }),
            SelDomain::Faces => Ok(ResolvedSelection {
                domain: SelDomain::Faces,
                verts: BTreeSet::new(),
                edges: BTreeSet::new(),
                faces: (0..mesh.faces.len()).collect(),
            }),
        },
        SelExpr::Id(id) => resolve_single_id(mesh, id, default_domain),
        SelExpr::EdgePair(a, b) => {
            let va = mesh
                .resolve_vert_ref(a)
                .ok_or_else(|| format!("undefined vertex '{a}' in edge({a}, {b})"))?;
            let vb = mesh
                .resolve_vert_ref(b)
                .ok_or_else(|| format!("undefined vertex '{b}' in edge({a}, {b})"))?;
            let key = mesh.edge_key_from_indices(va, vb);
            let adj = mesh.edge_adjacency();
            if !adj.contains_key(&key) {
                return Err(format!("edge({a}, {b}) does not exist in submesh '{}'", mesh.name));
            }
            let mut edges = BTreeSet::new();
            edges.insert(key);
            Ok(ResolvedSelection {
                domain: SelDomain::Edges,
                verts: BTreeSet::new(),
                edges,
                faces: BTreeSet::new(),
            })
        }
        SelExpr::Group(name) => {
            let g = mesh.groups.get(name).ok_or_else(|| {
                let avail: Vec<&str> = mesh.groups.keys().map(|s| s.as_str()).take(8).collect();
                format!(
                    "undefined group '@{name}' in submesh '{}' (available: {})",
                    mesh.name,
                    if avail.is_empty() {
                        "none".to_string()
                    } else {
                        avail.join(", ")
                    }
                )
            })?;
            let mut res = ResolvedSelection::empty(g.domain);
            match g.domain {
                SelDomain::Verts => {
                    for vid in &g.verts {
                        if let Some(&idx) = mesh.vert_index.get(vid) {
                            res.verts.insert(idx);
                        }
                    }
                }
                SelDomain::Edges => {
                    let adj = mesh.edge_adjacency();
                    for k in &g.edges {
                        if adj.contains_key(k) {
                            res.edges.insert(k.clone());
                        }
                    }
                }
                SelDomain::Faces => {
                    for fid in &g.faces {
                        if let Some(&idx) = mesh.face_index.get(fid) {
                            res.faces.insert(idx);
                        }
                    }
                }
            }
            Ok(res)
        }
        SelExpr::List(items) => {
            let mut acc: Option<ResolvedSelection> = None;
            for item in items {
                let r = eval_selection(mesh, item, default_domain)?;
                acc = Some(match acc {
                    None => r,
                    Some(prev) => combine_union(mesh, prev, r),
                });
            }
            Ok(acc.unwrap_or_else(|| ResolvedSelection::empty(default_domain)))
        }
        SelExpr::DomainCast(dom, inner) => {
            let r = eval_selection(mesh, inner, *dom)?;
            Ok(r.cast(*dom, mesh))
        }
        SelExpr::Loop(inner) => {
            let seeds = eval_selection(mesh, inner, SelDomain::Edges)?.to_edge_keys(mesh);
            let edges = expand_edge_loop(mesh, &seeds);
            Ok(ResolvedSelection {
                domain: SelDomain::Edges,
                verts: BTreeSet::new(),
                edges,
                faces: BTreeSet::new(),
            })
        }
        SelExpr::Ring(inner) => {
            let seeds = eval_selection(mesh, inner, SelDomain::Edges)?.to_edge_keys(mesh);
            let edges = expand_edge_ring(mesh, &seeds);
            Ok(ResolvedSelection {
                domain: SelDomain::Edges,
                verts: BTreeSet::new(),
                edges,
                faces: BTreeSet::new(),
            })
        }
        SelExpr::Boundary(inner) => {
            let r = eval_selection(mesh, inner, SelDomain::Faces)?;
            let face_set = r.to_face_indices(mesh);
            let mut edge_counts: BTreeMap<EdgeKey, usize> = BTreeMap::new();
            for &fi in &face_set {
                for (_, _, k) in mesh.face_edges(fi) {
                    *edge_counts.entry(k).or_insert(0) += 1;
                }
            }
            let edges: BTreeSet<EdgeKey> = edge_counts
                .into_iter()
                .filter(|(_, c)| *c == 1)
                .map(|(k, _)| k)
                .collect();
            Ok(ResolvedSelection {
                domain: SelDomain::Edges,
                verts: BTreeSet::new(),
                edges,
                faces: BTreeSet::new(),
            })
        }
        SelExpr::Grow(inner, steps) => {
            let mut r = eval_selection(mesh, inner, default_domain)?;
            for _ in 0..*steps {
                r = grow_once(mesh, r);
            }
            Ok(r)
        }
        SelExpr::Shrink(inner, steps) => {
            let mut r = eval_selection(mesh, inner, default_domain)?;
            for _ in 0..*steps {
                r = shrink_once(mesh, r);
            }
            Ok(r)
        }
        SelExpr::Linked(inner) => {
            let r = eval_selection(mesh, inner, default_domain)?;
            Ok(expand_linked(mesh, r))
        }
        SelExpr::Where { domain, preds } => eval_where(mesh, *domain, preds),
        SelExpr::Union(a, b) => {
            let ra = eval_selection(mesh, a, default_domain)?;
            let rb = eval_selection(mesh, b, ra.domain)?;
            Ok(combine_union(mesh, ra, rb))
        }
        SelExpr::Diff(a, b) => {
            let ra = eval_selection(mesh, a, default_domain)?;
            let rb = eval_selection(mesh, b, ra.domain)?.cast(ra.domain, mesh);
            let mut out = ra;
            match out.domain {
                SelDomain::Verts => {
                    for v in rb.verts {
                        out.verts.remove(&v);
                    }
                }
                SelDomain::Edges => {
                    for e in rb.edges {
                        out.edges.remove(&e);
                    }
                }
                SelDomain::Faces => {
                    for f in rb.faces {
                        out.faces.remove(&f);
                    }
                }
            }
            Ok(out)
        }
        SelExpr::Intersect(a, b) => {
            let ra = eval_selection(mesh, a, default_domain)?;
            let rb = eval_selection(mesh, b, ra.domain)?.cast(ra.domain, mesh);
            let mut out = ResolvedSelection::empty(ra.domain);
            match ra.domain {
                SelDomain::Verts => {
                    out.verts = ra.verts.intersection(&rb.verts).copied().collect();
                }
                SelDomain::Edges => {
                    out.edges = ra.edges.intersection(&rb.edges).cloned().collect();
                }
                SelDomain::Faces => {
                    out.faces = ra.faces.intersection(&rb.faces).copied().collect();
                }
            }
            Ok(out)
        }
    }
}

fn resolve_single_id(
    mesh: &PolyMesh,
    id: &str,
    default_domain: SelDomain,
) -> Result<ResolvedSelection, String> {
    match parse_face_corner_ref(id) {
        FaceCornerRef::Edge { .. } => {
            if let Some(k) = mesh.resolve_edge_ref(id) {
                let mut edges = BTreeSet::new();
                edges.insert(k);
                return Ok(ResolvedSelection {
                    domain: SelDomain::Edges,
                    verts: BTreeSet::new(),
                    edges,
                    faces: BTreeSet::new(),
                });
            }
        }
        FaceCornerRef::Vertex { .. } => {
            if let Some(vi) = mesh.resolve_vert_ref(id) {
                let mut verts = BTreeSet::new();
                verts.insert(vi);
                return Ok(ResolvedSelection {
                    domain: SelDomain::Verts,
                    verts,
                    edges: BTreeSet::new(),
                    faces: BTreeSet::new(),
                });
            }
        }
        FaceCornerRef::Face(_) => {}
    }

    match default_domain {
        SelDomain::Faces => {
            if let Some(&fi) = mesh.face_index.get(id) {
                let mut faces = BTreeSet::new();
                faces.insert(fi);
                return Ok(ResolvedSelection {
                    domain: SelDomain::Faces,
                    verts: BTreeSet::new(),
                    edges: BTreeSet::new(),
                    faces,
                });
            }
            if let Some(&vi) = mesh.vert_index.get(id) {
                let mut verts = BTreeSet::new();
                verts.insert(vi);
                return Ok(ResolvedSelection {
                    domain: SelDomain::Verts,
                    verts,
                    edges: BTreeSet::new(),
                    faces: BTreeSet::new(),
                });
            }
        }
        SelDomain::Verts => {
            if let Some(&vi) = mesh.vert_index.get(id) {
                let mut verts = BTreeSet::new();
                verts.insert(vi);
                return Ok(ResolvedSelection {
                    domain: SelDomain::Verts,
                    verts,
                    edges: BTreeSet::new(),
                    faces: BTreeSet::new(),
                });
            }
            if let Some(&fi) = mesh.face_index.get(id) {
                let mut faces = BTreeSet::new();
                faces.insert(fi);
                return Ok(ResolvedSelection {
                    domain: SelDomain::Faces,
                    verts: BTreeSet::new(),
                    edges: BTreeSet::new(),
                    faces,
                });
            }
        }
        SelDomain::Edges => {
            if let Some(&fi) = mesh.face_index.get(id) {
                let mut faces = BTreeSet::new();
                faces.insert(fi);
                return Ok(ResolvedSelection {
                    domain: SelDomain::Faces,
                    verts: BTreeSet::new(),
                    edges: BTreeSet::new(),
                    faces,
                }
                .cast(SelDomain::Edges, mesh));
            }
            if let Some(&vi) = mesh.vert_index.get(id) {
                let mut verts = BTreeSet::new();
                verts.insert(vi);
                return Ok(ResolvedSelection {
                    domain: SelDomain::Verts,
                    verts,
                    edges: BTreeSet::new(),
                    faces: BTreeSet::new(),
                });
            }
        }
    }

    Err(format!(
        "undefined element id '{id}' in submesh '{}'",
        mesh.name
    ))
}

fn combine_union(
    mesh: &PolyMesh,
    mut a: ResolvedSelection,
    b: ResolvedSelection,
) -> ResolvedSelection {
    let b = b.cast(a.domain, mesh);
    match a.domain {
        SelDomain::Verts => a.verts.extend(b.verts),
        SelDomain::Edges => a.edges.extend(b.edges),
        SelDomain::Faces => a.faces.extend(b.faces),
    }
    a
}

/// Edge loop expansion: across 4-valent vertices (or boundary vertices with 2 boundary edges),
/// step to the topologically opposite edge.
pub fn expand_edge_loop(mesh: &PolyMesh, seeds: &BTreeSet<EdgeKey>) -> BTreeSet<EdgeKey> {
    let adj = mesh.edge_adjacency();
    let v2f = mesh.vert_to_faces();
    let mut visited = seeds.clone();
    let mut queue: VecDeque<EdgeKey> = seeds.iter().cloned().collect();

    while let Some(edge) = queue.pop_front() {
        let (Some(&va), Some(&vb)) = (mesh.vert_index.get(&edge.a), mesh.vert_index.get(&edge.b))
        else {
            continue;
        };
        let is_boundary_edge = adj.get(&edge).is_some_and(|v| v.len() == 1);
        for &(cur_v, prev_v) in &[(va, vb), (vb, va)] {
            if is_boundary_edge {
                // Walk along boundary loop
                let mut next_b = Vec::new();
                for &fi in &v2f[cur_v] {
                    for (ea, eb, ek) in mesh.face_edges(fi) {
                        if (ea == cur_v || eb == cur_v)
                            && ek != edge
                            && adj.get(&ek).is_some_and(|v| v.len() == 1)
                        {
                            next_b.push(ek);
                        }
                    }
                }
                if next_b.len() == 1 && visited.insert(next_b[0].clone()) {
                    queue.push_back(next_b[0].clone());
                }
                continue;
            }

            // Interior edge: find incident edges at cur_v; if valence == 4, pick the edge sharing NO face with `edge`.
            let edge_faces: BTreeSet<usize> = adj
                .get(&edge)
                .map(|v| v.iter().map(|t| t.0).collect())
                .unwrap_or_default();

            let mut incident_edges: BTreeSet<EdgeKey> = BTreeSet::new();
            let mut non_sharing: Vec<EdgeKey> = Vec::new();
            for &fi in &v2f[cur_v] {
                for (ea, eb, ek) in mesh.face_edges(fi) {
                    if (ea == cur_v && eb != prev_v) || (eb == cur_v && ea != prev_v) {
                        incident_edges.insert(ek);
                    }
                }
            }
            // Total valence = incident_edges.len() + 1 (including `edge`)
            if incident_edges.len() == 3 {
                for ek in incident_edges {
                    let ek_faces: BTreeSet<usize> = adj
                        .get(&ek)
                        .map(|v| v.iter().map(|t| t.0).collect())
                        .unwrap_or_default();
                    if edge_faces.is_disjoint(&ek_faces) {
                        non_sharing.push(ek);
                    }
                }
                if non_sharing.len() == 1 && visited.insert(non_sharing[0].clone()) {
                    queue.push_back(non_sharing[0].clone());
                }
            }
        }
    }
    visited
}

/// Edge ring expansion: across quads, step to the opposite edge `(k + 2) % 4`.
pub fn expand_edge_ring(mesh: &PolyMesh, seeds: &BTreeSet<EdgeKey>) -> BTreeSet<EdgeKey> {
    let adj = mesh.edge_adjacency();
    let mut visited = seeds.clone();
    let mut queue: VecDeque<EdgeKey> = seeds.iter().cloned().collect();

    while let Some(edge) = queue.pop_front() {
        let Some(inc) = adj.get(&edge) else {
            continue;
        };
        for &(fi, corner, _, _) in inc {
            let f = &mesh.faces[fi];
            if f.verts.len() == 4 {
                let opp_k = (corner + 2) % 4;
                let oa = f.verts[opp_k];
                let ob = f.verts[(opp_k + 1) % 4];
                let opp_key = mesh.edge_key_from_indices(oa, ob);
                if visited.insert(opp_key.clone()) {
                    queue.push_back(opp_key);
                }
            }
        }
    }
    visited
}

fn grow_once(mesh: &PolyMesh, sel: ResolvedSelection) -> ResolvedSelection {
    match sel.domain {
        SelDomain::Verts => {
            let adj = mesh.vert_neighbors();
            let mut verts = sel.verts.clone();
            for &v in &sel.verts {
                verts.extend(adj[v].iter().copied());
            }
            ResolvedSelection {
                domain: SelDomain::Verts,
                verts,
                edges: BTreeSet::new(),
                faces: BTreeSet::new(),
            }
        }
        SelDomain::Edges => {
            let touched_verts = sel.to_vert_indices(mesh);
            let mut edges = sel.edges.clone();
            for (k, _) in mesh.edge_adjacency() {
                if let (Some(&a), Some(&b)) = (mesh.vert_index.get(&k.a), mesh.vert_index.get(&k.b))
                    && (touched_verts.contains(&a) || touched_verts.contains(&b))
                {
                    edges.insert(k);
                }
            }
            ResolvedSelection {
                domain: SelDomain::Edges,
                verts: BTreeSet::new(),
                edges,
                faces: BTreeSet::new(),
            }
        }
        SelDomain::Faces => {
            let touched_verts = sel.to_vert_indices(mesh);
            let mut faces = sel.faces.clone();
            for (fi, f) in mesh.faces.iter().enumerate() {
                if f.verts.iter().any(|v| touched_verts.contains(v)) {
                    faces.insert(fi);
                }
            }
            ResolvedSelection {
                domain: SelDomain::Faces,
                verts: BTreeSet::new(),
                edges: BTreeSet::new(),
                faces,
            }
        }
    }
}

fn shrink_once(mesh: &PolyMesh, sel: ResolvedSelection) -> ResolvedSelection {
    match sel.domain {
        SelDomain::Verts => {
            let adj = mesh.vert_neighbors();
            let verts = sel
                .verts
                .iter()
                .copied()
                .filter(|&v| adj[v].iter().all(|n| sel.verts.contains(n)))
                .collect();
            ResolvedSelection {
                domain: SelDomain::Verts,
                verts,
                edges: BTreeSet::new(),
                faces: BTreeSet::new(),
            }
        }
        SelDomain::Faces => {
            let v2f = mesh.vert_to_faces();
            let faces = sel
                .faces
                .iter()
                .copied()
                .filter(|&fi| {
                    mesh.faces[fi]
                        .verts
                        .iter()
                        .all(|&v| v2f[v].iter().all(|nf| sel.faces.contains(nf)))
                })
                .collect();
            ResolvedSelection {
                domain: SelDomain::Faces,
                verts: BTreeSet::new(),
                edges: BTreeSet::new(),
                faces,
            }
        }
        SelDomain::Edges => sel,
    }
}

fn expand_linked(mesh: &PolyMesh, sel: ResolvedSelection) -> ResolvedSelection {
    let start_verts = sel.to_vert_indices(mesh);
    let adj = mesh.vert_neighbors();
    let mut visited = start_verts.clone();
    let mut q: VecDeque<usize> = start_verts.into_iter().collect();
    while let Some(v) = q.pop_front() {
        for &n in &adj[v] {
            if visited.insert(n) {
                q.push_back(n);
            }
        }
    }
    let v_sel = ResolvedSelection {
        domain: SelDomain::Verts,
        verts: visited,
        edges: BTreeSet::new(),
        faces: BTreeSet::new(),
    };
    v_sel.cast(sel.domain, mesh)
}

fn eval_where(
    mesh: &PolyMesh,
    domain: SelDomain,
    preds: &[WherePred],
) -> Result<ResolvedSelection, String> {
    match domain {
        SelDomain::Faces => {
            let mut faces = BTreeSet::new();
            for fi in 0..mesh.faces.len() {
                let mut ok = true;
                for p in preds {
                    if !match_face_pred(mesh, fi, p)? {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    faces.insert(fi);
                }
            }
            Ok(ResolvedSelection {
                domain,
                verts: BTreeSet::new(),
                edges: BTreeSet::new(),
                faces,
            })
        }
        SelDomain::Edges => {
            let adj = mesh.edge_adjacency();
            let mut edges = BTreeSet::new();
            for (key, inc) in &adj {
                let mut ok = true;
                for p in preds {
                    if !match_edge_pred(mesh, key, inc.len(), &adj, p)? {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    edges.insert(key.clone());
                }
            }
            Ok(ResolvedSelection {
                domain,
                verts: BTreeSet::new(),
                edges,
                faces: BTreeSet::new(),
            })
        }
        SelDomain::Verts => {
            let vn = mesh.vert_neighbors();
            let mut verts = BTreeSet::new();
            for (vi, nbrs) in vn.iter().enumerate() {
                let mut ok = true;
                for p in preds {
                    if !match_vert_pred(mesh, vi, nbrs.len(), p)? {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    verts.insert(vi);
                }
            }
            Ok(ResolvedSelection {
                domain,
                verts,
                edges: BTreeSet::new(),
                faces: BTreeSet::new(),
            })
        }
    }
}

fn cmp_f64(lhs: f64, op: CmpOp, rhs: f64) -> bool {
    match op {
        CmpOp::Lt => lhs < rhs - EPS,
        CmpOp::Le => lhs <= rhs + EPS,
        CmpOp::Gt => lhs > rhs + EPS,
        CmpOp::Ge => lhs >= rhs - EPS,
        CmpOp::Eq => (lhs - rhs).abs() <= 1e-6,
        CmpOp::Ne => (lhs - rhs).abs() > 1e-6,
    }
}

fn match_face_pred(mesh: &PolyMesh, fi: usize, pred: &WherePred) -> Result<bool, String> {
    match pred {
        WherePred::NormalNear { dir, tol_rad } => {
            let n = mesh.face_normal(fi);
            Ok(n.angle_between(*dir) <= *tol_rad + 1e-7)
        }
        WherePred::InBox { min, max } => {
            let b = Aabb { min: *min, max: *max };
            Ok(b.contains(mesh.face_centroid(fi)))
        }
        WherePred::Coplanar { face_id, tol_rad } => {
            let &ref_fi = mesh
                .face_index
                .get(face_id)
                .ok_or_else(|| format!("undefined face '{face_id}' in coplanar()"))?;
            let ref_n = mesh.face_normal(ref_fi);
            let ref_p = mesh.face_centroid(ref_fi);
            let n = mesh.face_normal(fi);
            let p = mesh.face_centroid(fi);
            let angle_ok = n.angle_between(ref_n) <= *tol_rad + 1e-7;
            let dist_ok = (p - ref_p).dot(ref_n).abs() <= 1e-4;
            Ok(angle_ok && dist_ok)
        }
        WherePred::Area { op, value } => Ok(cmp_f64(mesh.face_area(fi), *op, *value)),
        _ => Err(format!("predicate {:?} is not valid for face queries", pred)),
    }
}

fn match_edge_pred(
    mesh: &PolyMesh,
    key: &EdgeKey,
    inc_count: usize,
    adj: &BTreeMap<EdgeKey, Vec<(usize, usize, usize, usize)>>,
    pred: &WherePred,
) -> Result<bool, String> {
    match pred {
        WherePred::InBox { min, max } => {
            let b = Aabb { min: *min, max: *max };
            let a = mesh.verts[mesh.vert_index[&key.a]].pos;
            let c = mesh.verts[mesh.vert_index[&key.b]].pos;
            Ok(b.contains((a + c) * 0.5))
        }
        WherePred::DihedralAngle { op, rad } => match mesh.edge_dihedral_angle(key, adj) {
            Some(ang) => Ok(cmp_f64(ang, *op, *rad)),
            None => Ok(false),
        },
        WherePred::Boundary => Ok(inc_count == 1),
        WherePred::Hard => Ok(mesh.is_edge_hard(key, adj)),
        WherePred::Crease { op, value } => {
            let w = mesh.edge_creases.get(key).copied().unwrap_or(0.0);
            Ok(cmp_f64(w, *op, *value))
        }
        _ => Err(format!("predicate {:?} is not valid for edge queries", pred)),
    }
}

fn match_vert_pred(
    mesh: &PolyMesh,
    vi: usize,
    valence: usize,
    pred: &WherePred,
) -> Result<bool, String> {
    match pred {
        WherePred::InBox { min, max } => {
            let b = Aabb { min: *min, max: *max };
            Ok(b.contains(mesh.verts[vi].pos))
        }
        WherePred::Crease { op, value } => Ok(cmp_f64(mesh.verts[vi].crease, *op, *value)),
        WherePred::Valence { op, value } => {
            Ok(cmp_f64(valence as f64, *op, *value as f64))
        }
        _ => Err(format!("predicate {:?} is not valid for vertex queries", pred)),
    }
}
