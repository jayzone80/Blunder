//! Free-Form Deformation (FFD) lattice supporting trilinear and clamped B-spline interpolation
//! in displacement form (guaranteeing bit-for-bit identity when undeformed).

use std::collections::{BTreeMap, BTreeSet};

use crate::dsl::{
    AxisSpec, LatticeBounds, LatticeEdit, LatticeEditKind, LatticeIndex, LatticeInterp,
    LatticePointSel, PivotSpec, PlaneSpec,
};
use crate::math::{Aabb, EPS, Plane, Quat, Vec3};
use crate::ops::transform::eval_falloff_curve;

#[derive(Debug, Clone)]
pub struct LatticeState {
    pub name: String,
    pub res: [usize; 3],
    pub interp: LatticeInterp,
    pub min: Vec3,
    pub max: Vec3,
    pub rest_points: Vec<Vec3>,
    pub deformed_points: Vec<Vec3>,
}

impl LatticeState {
    pub fn build(
        name: impl Into<String>,
        res: [usize; 3],
        interp: LatticeInterp,
        bounds: &LatticeBounds,
        target_aabb: Aabb,
    ) -> Result<Self, String> {
        if res[0] < 2 || res[1] < 2 || res[2] < 2 {
            return Err(format!(
                "lattice resolution must be at least [2, 2, 2], got {:?}",
                res
            ));
        }
        let (min, max) = match bounds {
            LatticeBounds::Fit { pad } => {
                if target_aabb.is_empty() {
                    return Err("lattice target has no vertices to fit".to_string());
                }
                let b = target_aabb.expanded(*pad);
                (b.min, b.max)
            }
            LatticeBounds::Explicit { min, max } => (*min, *max),
        };

        let gu = rest_abscissae(res[0], interp);
        let gv = rest_abscissae(res[1], interp);
        let gw = rest_abscissae(res[2], interp);

        let mut rest_points = Vec::with_capacity(res[0] * res[1] * res[2]);
        for &u_val in &gu {
            for &v_val in &gv {
                for &w_val in &gw {
                    let p = Vec3::new(
                        min.x + (max.x - min.x) * u_val,
                        min.y + (max.y - min.y) * v_val,
                        min.z + (max.z - min.z) * w_val,
                    );
                    rest_points.push(p);
                }
            }
        }
        let deformed_points = rest_points.clone();
        Ok(Self {
            name: name.into(),
            res,
            interp,
            min,
            max,
            rest_points,
            deformed_points,
        })
    }

    #[inline]
    pub fn idx(&self, i: usize, j: usize, k: usize) -> usize {
        (i * self.res[1] + j) * self.res[2] + k
    }

    pub fn apply_edits(&mut self, edits: &[LatticeEdit]) -> Result<(), String> {
        for edit in edits {
            match &edit.kind {
                LatticeEditKind::Move { sel, delta, params } => {
                    let indices = self.select_points(sel)?;
                    let weights = self.point_weights(&indices, params.falloff.as_ref());
                    for (idx, w) in weights {
                        self.deformed_points[idx] = (self.deformed_points[idx] + *delta * w).canon();
                    }
                }
                LatticeEditKind::Rotate {
                    sel,
                    axis,
                    angle_rad,
                    params,
                } => {
                    let indices = self.select_points(sel)?;
                    let weights = self.point_weights(&indices, params.falloff.as_ref());
                    let piv = self.resolve_pivot(&indices, &params.pivot);
                    let (axis_dir, line_piv) = match axis {
                        AxisSpec::X | AxisSpec::LocalX => (Vec3::X, None),
                        AxisSpec::Y | AxisSpec::LocalY => (Vec3::Y, None),
                        AxisSpec::Z | AxisSpec::LocalZ => (Vec3::Z, None),
                        AxisSpec::Normal => (Vec3::Y, None),
                        AxisSpec::Dir(d) => (d.try_normalized().unwrap_or(Vec3::Y), None),
                        AxisSpec::Line(p1, p2) => (
                            (*p2 - *p1).try_normalized().unwrap_or(Vec3::Y),
                            Some(*p1),
                        ),
                    };
                    let piv = line_piv.unwrap_or(piv);
                    for (idx, w) in weights {
                        let q = Quat::from_axis_angle(axis_dir, *angle_rad * w);
                        let rel = self.deformed_points[idx] - piv;
                        self.deformed_points[idx] = (piv + q.rotate_vec(rel)).canon();
                    }
                }
                LatticeEditKind::Scale {
                    sel,
                    factor,
                    params,
                } => {
                    let indices = self.select_points(sel)?;
                    let weights = self.point_weights(&indices, params.falloff.as_ref());
                    let piv = self.resolve_pivot(&indices, &params.pivot);
                    for (idx, w) in weights {
                        let f = Vec3::ONE.lerp(*factor, w);
                        let rel = self.deformed_points[idx] - piv;
                        self.deformed_points[idx] = (piv + rel.comp_mul(f)).canon();
                    }
                }
                LatticeEditKind::Align {
                    sel,
                    plane,
                    offset,
                    params,
                } => {
                    let indices = self.select_points(sel)?;
                    let weights = self.point_weights(&indices, params.falloff.as_ref());
                    let center = self.resolve_pivot(&indices, &PivotSpec::Center);
                    let pl = match plane {
                        PlaneSpec::X => Plane::from_point_normal(Vec3::new(*offset, 0.0, 0.0), Vec3::X),
                        PlaneSpec::Y | PlaneSpec::BestFit => {
                            Plane::from_point_normal(Vec3::new(0.0, *offset, 0.0), Vec3::Y)
                        }
                        PlaneSpec::Z => Plane::from_point_normal(Vec3::new(0.0, 0.0, *offset), Vec3::Z),
                        PlaneSpec::Explicit { normal, point } => {
                            let n = normal.try_normalized().unwrap_or(Vec3::Y);
                            Plane::from_point_normal(*point + n * *offset, n)
                        }
                        PlaneSpec::Face(_) => Plane::from_point_normal(center, Vec3::Y),
                    };
                    for (idx, w) in weights {
                        let p = self.deformed_points[idx];
                        self.deformed_points[idx] = p.lerp(pl.project_point(p), w).canon();
                    }
                }
            }
        }
        Ok(())
    }

    /// Evaluate deformed position for a point `p`.
    /// When undeformed, every delta is strictly 0.0 so `p` is returned bit-for-bit unchanged.
    pub fn deform_point(&self, p: Vec3) -> Vec3 {
        // Fast exact-identity check if no control point moved
        let mut any_delta = false;
        for (r, d) in self.rest_points.iter().zip(self.deformed_points.iter()) {
            if *r != *d {
                any_delta = true;
                break;
            }
        }
        if !any_delta {
            return p;
        }

        let size = self.max - self.min;
        let u = if size.x.abs() > EPS {
            ((p.x - self.min.x) / size.x).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let v = if size.y.abs() > EPS {
            ((p.y - self.min.y) / size.y).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let w = if size.z.abs() > EPS {
            ((p.z - self.min.z) / size.z).clamp(0.0, 1.0)
        } else {
            0.5
        };

        let bu = basis_weights(self.res[0], self.interp, u);
        let bv = basis_weights(self.res[1], self.interp, v);
        let bw = basis_weights(self.res[2], self.interp, w);

        let mut disp = Vec3::ZERO;
        for (i, &wu) in bu.iter().enumerate() {
            if wu == 0.0 {
                continue;
            }
            for (j, &wv) in bv.iter().enumerate() {
                if wv == 0.0 {
                    continue;
                }
                let wuv = wu * wv;
                for (k, &ww) in bw.iter().enumerate() {
                    if ww == 0.0 {
                        continue;
                    }
                    let idx = self.idx(i, j, k);
                    let dp = self.deformed_points[idx] - self.rest_points[idx];
                    disp += dp * (wuv * ww);
                }
            }
        }
        (p + disp).canon()
    }

    fn select_points(&self, sel: &LatticePointSel) -> Result<BTreeSet<usize>, String> {
        let us = expand_lattice_index(&sel.u, self.res[0], "u")?;
        let vs = expand_lattice_index(&sel.v, self.res[1], "v")?;
        let ws = expand_lattice_index(&sel.w, self.res[2], "w")?;
        let mut out = BTreeSet::new();
        for &i in &us {
            for &j in &vs {
                for &k in &ws {
                    out.insert(self.idx(i, j, k));
                }
            }
        }
        Ok(out)
    }

    fn resolve_pivot(&self, indices: &BTreeSet<usize>, pivot: &PivotSpec) -> Vec3 {
        match pivot {
            PivotSpec::Origin => Vec3::ZERO,
            PivotSpec::Point(p) => *p,
            PivotSpec::Bbox => {
                Aabb::from_points(indices.iter().map(|&i| self.deformed_points[i])).center()
            }
            _ => {
                if indices.is_empty() {
                    return Vec3::ZERO;
                }
                let mut sum = Vec3::ZERO;
                for &i in indices {
                    sum += self.deformed_points[i];
                }
                sum / (indices.len() as f64)
            }
        }
    }

    fn point_weights(
        &self,
        selected: &BTreeSet<usize>,
        falloff: Option<&crate::dsl::FalloffSpec>,
    ) -> BTreeMap<usize, f64> {
        let mut weights = BTreeMap::new();
        for &idx in selected {
            weights.insert(idx, 1.0);
        }
        let Some(fo) = falloff else {
            return weights;
        };
        if fo.radius <= EPS {
            return weights;
        }
        // Compute shortest distance in lattice space (grid hops if connected, or world distance)
        let coords = |idx: usize| -> (usize, usize, usize) {
            let k = idx % self.res[2];
            let tmp = idx / self.res[2];
            let j = tmp % self.res[1];
            let i = tmp / self.res[1];
            (i, j, k)
        };
        for idx in 0..self.deformed_points.len() {
            if selected.contains(&idx) {
                continue;
            }
            let p = self.deformed_points[idx];
            let (i, j, k) = coords(idx);
            let mut min_d = f64::INFINITY;
            for &si in selected {
                let d = if fo.connected {
                    let (si_u, si_v, si_w) = coords(si);
                    let du = i.abs_diff(si_u) as f64;
                    let dv = j.abs_diff(si_v) as f64;
                    let dw = k.abs_diff(si_w) as f64;
                    (du + dv + dw).min(p.dist(self.deformed_points[si]))
                } else {
                    p.dist(self.deformed_points[si])
                };
                if d < min_d {
                    min_d = d;
                }
            }
            if min_d <= fo.radius + EPS {
                let w = eval_falloff_curve(fo.curve, min_d, fo.radius);
                if w > 0.0 {
                    weights.insert(idx, w);
                }
            }
        }
        weights
    }
}

fn expand_lattice_index(idx: &LatticeIndex, limit: usize, axis: &str) -> Result<Vec<usize>, String> {
    match *idx {
        LatticeIndex::All => Ok((0..limit).collect()),
        LatticeIndex::Single(i) => {
            if i >= limit {
                return Err(format!(
                    "lattice index {axis}={i} out of bounds (resolution is {limit})"
                ));
            }
            Ok(vec![i])
        }
        LatticeIndex::Range(a, b) => {
            if a > b || b >= limit {
                return Err(format!(
                    "lattice range {axis}={a}..{b} out of bounds (resolution is {limit})"
                ));
            }
            Ok((a..=b).collect())
        }
    }
}

/// Clamped open-uniform knot vector for `n` control points of degree `p = min(3, n - 1)`.
fn clamped_knots(n: usize, p: usize) -> Vec<f64> {
    let m = n + p + 1;
    let mut knots = vec![0.0; m];
    let interior = n - p;
    for (idx, k) in knots.iter_mut().enumerate() {
        if idx <= p {
            *k = 0.0;
        } else if idx >= n {
            *k = 1.0;
        } else {
            *k = (idx - p) as f64 / (interior as f64);
        }
    }
    knots
}

/// Rest control point abscissae in `[0, 1]` so affine transforms reproduce identically.
fn rest_abscissae(n: usize, interp: LatticeInterp) -> Vec<f64> {
    match interp {
        LatticeInterp::Linear => (0..n).map(|i| i as f64 / ((n - 1) as f64)).collect(),
        LatticeInterp::BSpline => {
            let p = 3.min(n - 1);
            let knots = clamped_knots(n, p);
            (0..n)
                .map(|i| {
                    let sum: f64 = knots[i + 1..=i + p].iter().sum();
                    sum / (p as f64)
                })
                .collect()
        }
    }
}

/// Cox-de Boor B-spline basis (or piecewise-linear hat basis for `Linear`) summing to 1.0.
fn basis_weights(n: usize, interp: LatticeInterp, t: f64) -> Vec<f64> {
    let t = t.clamp(0.0, 1.0);
    match interp {
        LatticeInterp::Linear => {
            let mut w = vec![0.0; n];
            let scaled = t * ((n - 1) as f64);
            let i0 = (scaled.floor() as usize).min(n - 2);
            let frac = scaled - (i0 as f64);
            w[i0] = 1.0 - frac;
            w[i0 + 1] = frac;
            w
        }
        LatticeInterp::BSpline => {
            let p = 3.min(n - 1);
            let knots = clamped_knots(n, p);
            let mut b = vec![0.0; n];
            // Degree 0
            if (t - 1.0).abs() <= EPS {
                b[n - 1] = 1.0;
            } else {
                for i in 0..n {
                    if t >= knots[i] && t < knots[i + 1] {
                        b[i] = 1.0;
                    }
                }
            }
            // Elevate to degree p
            for d in 1..=p {
                let mut next = vec![0.0; n];
                for i in 0..n {
                    let denom1 = knots[i + d] - knots[i];
                    let term1 = if denom1 > EPS {
                        ((t - knots[i]) / denom1) * b[i]
                    } else {
                        0.0
                    };
                    let term2 = if i + 1 < n {
                        let denom2 = knots[i + d + 1] - knots[i + 1];
                        if denom2 > EPS {
                            ((knots[i + d + 1] - t) / denom2) * b[i + 1]
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    };
                    next[i] = term1 + term2;
                }
                b = next;
            }
            b
        }
    }
}
