//! Component transforms (`move`, `rotate`, `scale`, `slide`, `align`), whole-submesh `transform`,
//! pivot/orientation frames, and proportional editing (6 falloff curves, geodesic & Euclidean).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};

use crate::dsl::{
    AxisSpec, FalloffCurve, FalloffSpec, NormalMoveMode, OrientSpec, PivotSpec, PlaneSpec,
    SelDomain, SelExpr, TransformParams,
};
use crate::math::{Aabb, EPS, Mat4, Plane, Quat, Vec3};
use crate::mesh::PolyMesh;
use crate::mesh::select::{ResolvedSelection, eval_selection};

/// Evaluate a proportional-editing falloff curve at normalized distance `t = dist / radius`.
pub fn eval_falloff_curve(curve: FalloffCurve, dist: f64, radius: f64) -> f64 {
    if dist <= 0.0 {
        return 1.0;
    }
    if radius <= EPS || dist > radius {
        return 0.0;
    }
    let t = (dist / radius).clamp(0.0, 1.0);
    let u = 1.0 - t;
    match curve {
        FalloffCurve::Smooth => u * u * (3.0 - 2.0 * u),
        FalloffCurve::Sphere => (1.0 - t * t).max(0.0).sqrt(),
        FalloffCurve::Root => u.max(0.0).sqrt(),
        FalloffCurve::Linear => u,
        FalloffCurve::Sharp => u * u,
        FalloffCurve::Constant => 1.0,
    }
}

#[derive(Copy, Clone, PartialEq)]
struct HeapItem {
    dist: f64,
    vert: usize,
}

impl Eq for HeapItem {}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .dist
            .total_cmp(&self.dist)
            .then_with(|| other.vert.cmp(&self.vert))
    }
}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Compute per-vertex transform weights in `[0.0, 1.0]` for selected vertices plus optional falloff.
pub fn compute_vert_weights(
    mesh: &PolyMesh,
    selected: &BTreeSet<usize>,
    falloff: Option<&FalloffSpec>,
) -> Result<BTreeMap<usize, f64>, String> {
    let mut weights: BTreeMap<usize, f64> = BTreeMap::new();
    for &vi in selected {
        weights.insert(vi, 1.0);
    }
    let Some(fo) = falloff else {
        return Ok(weights);
    };
    if fo.radius <= EPS {
        return Ok(weights);
    }

    let scope_verts: Option<BTreeSet<usize>> = if let Some(ref scope_expr) = fo.scope {
        let r = eval_selection(mesh, scope_expr, SelDomain::Verts)?;
        Some(r.to_vert_indices(mesh))
    } else {
        None
    };

    if fo.connected {
        let nbrs = mesh.vert_neighbors();
        let mut dists = vec![f64::INFINITY; mesh.verts.len()];
        let mut heap = BinaryHeap::new();
        for &vi in selected {
            dists[vi] = 0.0;
            heap.push(HeapItem {
                dist: 0.0,
                vert: vi,
            });
        }
        while let Some(HeapItem { dist, vert }) = heap.pop() {
            if dist > dists[vert] + EPS || dist > fo.radius + EPS {
                continue;
            }
            for &nv in &nbrs[vert] {
                if let Some(ref sc) = scope_verts
                    && !sc.contains(&nv)
                {
                    continue;
                }
                let step = mesh.verts[vert].pos.dist(mesh.verts[nv].pos);
                let nd = dist + step;
                if nd < dists[nv] && nd <= fo.radius + EPS {
                    dists[nv] = nd;
                    heap.push(HeapItem { dist: nd, vert: nv });
                }
            }
        }
        for (vi, &d) in dists.iter().enumerate() {
            if d.is_finite() && d <= fo.radius + EPS {
                let w = eval_falloff_curve(fo.curve, d, fo.radius);
                if w > 0.0 {
                    weights.insert(vi, w);
                }
            }
        }
    } else {
        let sel_positions: Vec<Vec3> = selected.iter().map(|&vi| mesh.verts[vi].pos).collect();
        for (vi, v) in mesh.verts.iter().enumerate() {
            if selected.contains(&vi) {
                continue;
            }
            if let Some(ref sc) = scope_verts
                && !sc.contains(&vi)
            {
                continue;
            }
            let p = v.pos;
            let mut min_d = f64::INFINITY;
            for &sp in &sel_positions {
                let d = p.dist(sp);
                if d < min_d {
                    min_d = d;
                }
            }
            if min_d <= fo.radius + EPS {
                let w = eval_falloff_curve(fo.curve, min_d, fo.radius);
                if w > 0.0 {
                    weights.insert(vi, w);
                }
            }
        }
    }

    Ok(weights)
}

/// Apply whole-submesh affine transform (`transform` op).
pub fn apply_submesh_transform(
    mesh: &mut PolyMesh,
    translate: Vec3,
    rotate_rad: Vec3,
    scale: Vec3,
    pivot: &PivotSpec,
) -> Result<(), String> {
    let all_verts: BTreeSet<usize> = (0..mesh.verts.len()).collect();
    let piv = resolve_pivot(mesh, &all_verts, pivot)?;
    let q = Quat::from_euler_xyz(rotate_rad.x, rotate_rad.y, rotate_rad.z);
    let m = Mat4::translation(translate + piv)
        * Mat4::from_quat(q)
        * Mat4::scale(scale)
        * Mat4::translation(-piv);
    let flip = m.det3() < 0.0;

    for v in &mut mesh.verts {
        v.pos = m.mul_point(v.pos).canon();
    }
    mesh.local_origin = m.mul_point(mesh.local_origin).canon();
    for ax in &mut mesh.local_axes {
        *ax = q.rotate_vec(*ax).normalized();
    }
    if flip {
        for f in &mut mesh.faces {
            f.verts.reverse();
        }
    }
    Ok(())
}

pub fn apply_move(
    mesh: &mut PolyMesh,
    sel_expr: &SelExpr,
    delta: Option<Vec3>,
    along_normal: Option<(f64, NormalMoveMode)>,
    params: &TransformParams,
) -> Result<BTreeMap<usize, f64>, String> {
    let sel = eval_selection(mesh, sel_expr, SelDomain::Faces)?;
    let sel_verts = sel.to_vert_indices(mesh);
    if sel_verts.is_empty() {
        return Err("move selection matched zero elements".to_string());
    }
    let weights = compute_vert_weights(mesh, &sel_verts, params.falloff.as_ref())?;
    let avg_n = selection_average_normal(mesh, &sel, &sel_verts);
    let frame = resolve_orient_frame(mesh, &params.orient, avg_n);

    if let Some((dist, mode)) = along_normal {
        match mode {
            NormalMoveMode::Average => {
                let d = avg_n * dist;
                for (&vi, &w) in &weights {
                    mesh.verts[vi].pos = (mesh.verts[vi].pos + d * w).canon();
                }
            }
            NormalMoveMode::Individual => {
                let v_normals = compute_vertex_normals_simple(mesh);
                for (&vi, &w) in &weights {
                    let n = v_normals[vi];
                    mesh.verts[vi].pos = (mesh.verts[vi].pos + n * (dist * w)).canon();
                }
            }
        }
    } else if let Some(raw_delta) = delta {
        let world_delta = frame[0] * raw_delta.x + frame[1] * raw_delta.y + frame[2] * raw_delta.z;
        for (&vi, &w) in &weights {
            mesh.verts[vi].pos = (mesh.verts[vi].pos + world_delta * w).canon();
        }
    }
    Ok(weights)
}

pub fn apply_rotate(
    mesh: &mut PolyMesh,
    sel_expr: &SelExpr,
    axis_spec: &AxisSpec,
    angle_rad: f64,
    params: &TransformParams,
) -> Result<BTreeMap<usize, f64>, String> {
    let sel = eval_selection(mesh, sel_expr, SelDomain::Faces)?;
    let sel_verts = sel.to_vert_indices(mesh);
    if sel_verts.is_empty() {
        return Err("rotate selection matched zero elements".to_string());
    }
    let weights = compute_vert_weights(mesh, &sel_verts, params.falloff.as_ref())?;
    let avg_n = selection_average_normal(mesh, &sel, &sel_verts);

    let (axis_dir, line_pivot) = resolve_axis(mesh, axis_spec, avg_n)?;

    if matches!(params.pivot, PivotSpec::Individual) && params.falloff.is_none() {
        let islands = partition_islands(mesh, &sel);
        for island in islands {
            let piv = mean_vert_pos(mesh, &island);
            let q = Quat::from_axis_angle(axis_dir, angle_rad);
            for vi in island {
                let rel = mesh.verts[vi].pos - piv;
                mesh.verts[vi].pos = (piv + q.rotate_vec(rel)).canon();
            }
        }
    } else {
        let piv = match line_pivot {
            Some(lp) => lp,
            None => resolve_pivot(mesh, &sel_verts, &params.pivot)?,
        };
        for (&vi, &w) in &weights {
            let q = Quat::from_axis_angle(axis_dir, angle_rad * w);
            let rel = mesh.verts[vi].pos - piv;
            mesh.verts[vi].pos = (piv + q.rotate_vec(rel)).canon();
        }
    }
    Ok(weights)
}

pub fn apply_scale(
    mesh: &mut PolyMesh,
    sel_expr: &SelExpr,
    factor: Vec3,
    params: &TransformParams,
) -> Result<BTreeMap<usize, f64>, String> {
    let sel = eval_selection(mesh, sel_expr, SelDomain::Faces)?;
    let sel_verts = sel.to_vert_indices(mesh);
    if sel_verts.is_empty() {
        return Err("scale selection matched zero elements".to_string());
    }
    let weights = compute_vert_weights(mesh, &sel_verts, params.falloff.as_ref())?;
    let avg_n = selection_average_normal(mesh, &sel, &sel_verts);
    let frame = resolve_orient_frame(mesh, &params.orient, avg_n);

    if matches!(params.pivot, PivotSpec::Individual) && params.falloff.is_none() {
        let islands = partition_islands(mesh, &sel);
        for island in islands {
            let piv = mean_vert_pos(mesh, &island);
            for vi in island {
                mesh.verts[vi].pos = scale_point_in_frame(mesh.verts[vi].pos, piv, frame, factor);
            }
        }
    } else {
        let piv = resolve_pivot(mesh, &sel_verts, &params.pivot)?;
        for (&vi, &w) in &weights {
            let f = Vec3::ONE.lerp(factor, w);
            mesh.verts[vi].pos = scale_point_in_frame(mesh.verts[vi].pos, piv, frame, f);
        }
    }
    Ok(weights)
}

fn scale_point_in_frame(p: Vec3, piv: Vec3, frame: [Vec3; 3], factor: Vec3) -> Vec3 {
    let rel = p - piv;
    let lx = rel.dot(frame[0]) * factor.x;
    let ly = rel.dot(frame[1]) * factor.y;
    let lz = rel.dot(frame[2]) * factor.z;
    (piv + frame[0] * lx + frame[1] * ly + frame[2] * lz).canon()
}

pub fn apply_slide(
    mesh: &mut PolyMesh,
    sel_expr: &SelExpr,
    amount: f64,
    dir: Option<Vec3>,
    toward: Option<&str>,
    clamp: bool,
    params: &TransformParams,
) -> Result<BTreeMap<usize, f64>, String> {
    let sel = eval_selection(mesh, sel_expr, SelDomain::Edges)?;
    let sel_verts = sel.to_vert_indices(mesh);
    if sel_verts.is_empty() {
        return Err("slide selection matched zero elements".to_string());
    }
    let weights = compute_vert_weights(mesh, &sel_verts, params.falloff.as_ref())?;
    let nbrs = mesh.vert_neighbors();
    let toward_pos = match toward {
        Some(tid) => {
            let vi = mesh
                .resolve_vert_ref(tid)
                .ok_or_else(|| format!("undefined slide target vertex '{tid}'"))?;
            Some(mesh.verts[vi].pos)
        }
        None => None,
    };

    let amount = if clamp {
        amount.clamp(-0.999, 0.999)
    } else {
        amount
    };

    // Snapshot initial positions so every vertex slides along original adjacent edges.
    let orig_pos: Vec<Vec3> = mesh.verts.iter().map(|v| v.pos).collect();
    let mut new_pos = orig_pos.clone();

    for (&vi, &w) in &weights {
        let p = orig_pos[vi];
        // Candidate slide neighbors: adjacent vertices NOT in the selected edge/vertex set (or all if isolated).
        let mut cands: Vec<usize> = nbrs[vi]
            .iter()
            .copied()
            .filter(|n| !sel_verts.contains(n))
            .collect();
        if cands.is_empty() {
            cands = nbrs[vi].iter().copied().collect();
        }
        if cands.is_empty() {
            continue;
        }
        let pref_dir = if let Some(d) = dir {
            d.normalized()
        } else if let Some(tp) = toward_pos {
            (tp - p).normalized()
        } else {
            // Deterministic canonical direction along first non-selected neighbor (or +Y/+X/+Z tie-break)
            (orig_pos[cands[0]] - p).normalized()
        };

        // Pick neighbor most aligned with `sign(amount) * pref_dir`
        let target_dir = if amount >= 0.0 { pref_dir } else { -pref_dir };
        let best_nv = *cands
            .iter()
            .max_by(|&&a, &&b| {
                let da = (orig_pos[a] - p).normalized().dot(target_dir);
                let db = (orig_pos[b] - p).normalized().dot(target_dir);
                da.total_cmp(&db)
            })
            .unwrap();
        let target = orig_pos[best_nv];
        let t = amount.abs() * w;
        new_pos[vi] = p.lerp(target, t).canon();
    }

    for (vi, p) in new_pos.into_iter().enumerate() {
        mesh.verts[vi].pos = p;
    }
    Ok(weights)
}

pub fn apply_align(
    mesh: &mut PolyMesh,
    sel_expr: &SelExpr,
    plane_spec: &PlaneSpec,
    offset: f64,
    params: &TransformParams,
) -> Result<BTreeMap<usize, f64>, String> {
    let sel = eval_selection(mesh, sel_expr, SelDomain::Verts)?;
    let sel_verts = sel.to_vert_indices(mesh);
    if sel_verts.is_empty() {
        return Err("align selection matched zero elements".to_string());
    }
    let weights = compute_vert_weights(mesh, &sel_verts, params.falloff.as_ref())?;
    let center = mean_vert_pos(mesh, &sel_verts);

    let plane = match plane_spec {
        PlaneSpec::X => Plane::from_point_normal(Vec3::new(offset, 0.0, 0.0), Vec3::X),
        PlaneSpec::Y => Plane::from_point_normal(Vec3::new(0.0, offset, 0.0), Vec3::Y),
        PlaneSpec::Z => Plane::from_point_normal(Vec3::new(0.0, 0.0, offset), Vec3::Z),
        PlaneSpec::Face(fid) => {
            let &fi = mesh
                .face_index
                .get(fid)
                .ok_or_else(|| format!("undefined face '{fid}' in align plane"))?;
            let n = mesh.face_normal(fi);
            let p = mesh.face_centroid(fi) + n * offset;
            Plane::from_point_normal(p, n)
        }
        PlaneSpec::Explicit { normal, point } => {
            let n = normal.try_normalized().unwrap_or(Vec3::Y);
            Plane::from_point_normal(*point + n * offset, n)
        }
        PlaneSpec::BestFit => {
            let n = best_fit_normal(mesh, &sel, &sel_verts);
            Plane::from_point_normal(center + n * offset, n)
        }
    };

    for (&vi, &w) in &weights {
        let p = mesh.verts[vi].pos;
        let proj = plane.project_point(p);
        mesh.verts[vi].pos = p.lerp(proj, w).canon();
    }
    Ok(weights)
}

fn best_fit_normal(mesh: &PolyMesh, sel: &ResolvedSelection, verts: &BTreeSet<usize>) -> Vec3 {
    let avg_n = selection_average_normal(mesh, sel, verts);
    if avg_n.len_sq() > EPS {
        return avg_n;
    }
    // Newell fallback across ordered points
    let pts: Vec<Vec3> = verts.iter().map(|&vi| mesh.verts[vi].pos).collect();
    if pts.len() >= 3 {
        let n = (pts[1] - pts[0]).cross(pts[2] - pts[0]);
        if let Some(un) = n.try_normalized() {
            return un;
        }
    }
    Vec3::Y
}

pub fn resolve_pivot(
    mesh: &PolyMesh,
    sel_verts: &BTreeSet<usize>,
    pivot: &PivotSpec,
) -> Result<Vec3, String> {
    match pivot {
        PivotSpec::Origin => Ok(Vec3::ZERO),
        PivotSpec::Center | PivotSpec::Individual => Ok(mean_vert_pos(mesh, sel_verts)),
        PivotSpec::Bbox => {
            let b = Aabb::from_points(sel_verts.iter().map(|&vi| mesh.verts[vi].pos));
            Ok(b.center())
        }
        PivotSpec::Vertex(vid) => {
            let vi = mesh
                .resolve_vert_ref(vid)
                .ok_or_else(|| format!("undefined pivot vertex '{vid}'"))?;
            Ok(mesh.verts[vi].pos)
        }
        PivotSpec::Point(p) => Ok(*p),
    }
}

pub fn resolve_orient_frame(mesh: &PolyMesh, orient: &OrientSpec, avg_n: Vec3) -> [Vec3; 3] {
    match orient {
        OrientSpec::World => [Vec3::X, Vec3::Y, Vec3::Z],
        OrientSpec::Local => mesh.local_axes,
        OrientSpec::Normal => {
            let (t, b, n) = avg_n.orthonormal_basis();
            [t, b, n]
        }
        OrientSpec::Axis(v) => {
            let (t, b, n) = v.orthonormal_basis();
            [t, b, n]
        }
    }
}

pub fn resolve_axis(
    mesh: &PolyMesh,
    axis: &AxisSpec,
    avg_n: Vec3,
) -> Result<(Vec3, Option<Vec3>), String> {
    match axis {
        AxisSpec::X => Ok((Vec3::X, None)),
        AxisSpec::Y => Ok((Vec3::Y, None)),
        AxisSpec::Z => Ok((Vec3::Z, None)),
        AxisSpec::LocalX => Ok((mesh.local_axes[0], None)),
        AxisSpec::LocalY => Ok((mesh.local_axes[1], None)),
        AxisSpec::LocalZ => Ok((mesh.local_axes[2], None)),
        AxisSpec::Normal => Ok((avg_n.try_normalized().unwrap_or(Vec3::Y), None)),
        AxisSpec::Dir(d) => Ok((
            d.try_normalized()
                .ok_or_else(|| "zero-length rotation axis".to_string())?,
            None,
        )),
        AxisSpec::Line(p1, p2) => {
            let d = (*p2 - *p1)
                .try_normalized()
                .ok_or_else(|| "degenerate rotation axis line (identical endpoints)".to_string())?;
            Ok((d, Some(*p1)))
        }
    }
}

pub fn mean_vert_pos(mesh: &PolyMesh, verts: &BTreeSet<usize>) -> Vec3 {
    if verts.is_empty() {
        return Vec3::ZERO;
    }
    let mut sum = Vec3::ZERO;
    for &vi in verts {
        sum += mesh.verts[vi].pos;
    }
    sum / (verts.len() as f64)
}

fn selection_average_normal(
    mesh: &PolyMesh,
    sel: &ResolvedSelection,
    sel_verts: &BTreeSet<usize>,
) -> Vec3 {
    let mut acc = Vec3::ZERO;
    let face_set = sel.to_face_indices(mesh);
    if !face_set.is_empty() {
        for fi in face_set {
            acc += mesh.face_normal(fi);
        }
    } else {
        let v2f = mesh.vert_to_faces();
        for &vi in sel_verts {
            for &fi in &v2f[vi] {
                acc += mesh.face_normal(fi);
            }
        }
    }
    acc.try_normalized().unwrap_or(Vec3::Y)
}

fn compute_vertex_normals_simple(mesh: &PolyMesh) -> Vec<Vec3> {
    let v2f = mesh.vert_to_faces();
    (0..mesh.verts.len())
        .map(|vi| {
            let mut acc = Vec3::ZERO;
            for &fi in &v2f[vi] {
                acc += mesh.face_normal(fi);
            }
            acc.try_normalized().unwrap_or(Vec3::Y)
        })
        .collect()
}

fn partition_islands(mesh: &PolyMesh, sel: &ResolvedSelection) -> Vec<BTreeSet<usize>> {
    if matches!(sel.domain, SelDomain::Faces) && sel.faces.len() > 1 {
        // Connected components of selected faces (if disjoint) or per-face if all touching
        let mut islands: Vec<BTreeSet<usize>> = Vec::new();
        let mut visited = BTreeSet::new();
        for &fi in &sel.faces {
            if !visited.insert(fi) {
                continue;
            }
            let mut comp_verts = BTreeSet::new();
            let mut q = VecDeque::new();
            q.push_back(fi);
            while let Some(cur) = q.pop_front() {
                for &vi in &mesh.faces[cur].verts {
                    comp_verts.insert(vi);
                }
                for &other in &sel.faces {
                    if !visited.contains(&other)
                        && mesh.faces[other]
                            .verts
                            .iter()
                            .any(|v| mesh.faces[cur].verts.contains(v))
                    {
                        visited.insert(other);
                        q.push_back(other);
                    }
                }
            }
            islands.push(comp_verts);
        }
        return islands;
    }
    // Fallback: connected components of selected vertices
    let sel_verts = sel.to_vert_indices(mesh);
    let nbrs = mesh.vert_neighbors();
    let mut visited = BTreeSet::new();
    let mut islands = Vec::new();
    for &seed in &sel_verts {
        if !visited.insert(seed) {
            continue;
        }
        let mut comp = BTreeSet::new();
        let mut q = VecDeque::new();
        q.push_back(seed);
        comp.insert(seed);
        while let Some(v) = q.pop_front() {
            for &n in &nbrs[v] {
                if sel_verts.contains(&n) && visited.insert(n) {
                    comp.insert(n);
                    q.push_back(n);
                }
            }
        }
        islands.push(comp);
    }
    islands
}
