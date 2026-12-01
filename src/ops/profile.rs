//! Profile-based geometry operations: `revolve` and `sweep` (using Bishop rotation-minimizing frames).
//! Both operate strictly on agent-authored profiles and paths (no built-in primitive generators).

use std::collections::BTreeSet;

use crate::dsl::{AxisSpec, FaceStrength, PathDecl, ProfileDecl, Span, SweepFrame};
use crate::math::{EPS, Quat, Vec3};
use crate::mesh::{Origin, PolyMesh, SelectionGroup};

/// Minimum number of authored profile points required for `revolve` and `sweep`.
/// Single constant so this policy can be tightened cleanly later if desired.
pub const MIN_PROFILE_POINTS: usize = 2;

#[allow(clippy::too_many_arguments)]
pub fn apply_revolve(
    mesh: &mut PolyMesh,
    op_id: &str,
    profile: &ProfileDecl,
    axis: &AxisSpec,
    origin: Vec3,
    segments: usize,
    angle_rad: f64,
    cap: bool,
    span: &Span,
) -> Result<(), String> {
    if profile.points.len() < MIN_PROFILE_POINTS {
        return Err(format!(
            "profile '{}' has {} point(s); at least {MIN_PROFILE_POINTS} authored points are required",
            profile.name,
            profile.points.len()
        ));
    }
    if segments < 3 {
        return Err(format!("revolve requires at least 3 segments, got {segments}"));
    }

    let (axis_dir, axis_origin) = match axis {
        AxisSpec::X | AxisSpec::LocalX => (Vec3::X, origin),
        AxisSpec::Y | AxisSpec::LocalY => (Vec3::Y, origin),
        AxisSpec::Z | AxisSpec::LocalZ => (Vec3::Z, origin),
        AxisSpec::Normal => (Vec3::Y, origin),
        AxisSpec::Dir(d) => (
            d.try_normalized()
                .ok_or_else(|| "zero-length revolve axis".to_string())?,
            origin,
        ),
        AxisSpec::Line(p1, p2) => (
            (*p2 - *p1)
                .try_normalized()
                .ok_or_else(|| "degenerate revolve axis line".to_string())?,
            *p1,
        ),
    };

    // Build orthonormal frame (radial_x, axis_dir) so 2D profile (r, h) maps to `origin + r*radial + h*axis_dir`
    let ref_v = if axis_dir.x.abs() < 0.9 {
        Vec3::X
    } else {
        Vec3::Z
    };
    let radial_0 = (ref_v - axis_dir * ref_v.dot(axis_dir)).normalized();

    let full_turn = (angle_rad.abs() - std::f64::consts::TAU).abs() <= 1e-4;
    let num_rings = if full_turn { segments } else { segments + 1 };
    let n_pts = profile.points.len();

    // Determine which profile points lie on the revolution axis (r ~ 0 -> single pole vertex!)
    let mut pole_vert: Vec<Option<usize>> = vec![None; n_pts];
    let mut rings: Vec<Vec<usize>> = vec![vec![0; n_pts]; num_rings];

    for (pi, pt) in profile.points.iter().enumerate() {
        let r = pt.pos[0];
        let h = pt.pos[1];
        if r.abs() <= 1e-6 {
            let pos = axis_origin + axis_dir * h;
            let vi = mesh.add_vert_unique(
                format!("{op_id}.pole.{}", pt.id),
                pos,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![pt.id.clone()],
                },
            );
            pole_vert[pi] = Some(vi);
            for ring in &mut rings {
                ring[pi] = vi;
            }
        } else {
            for (ri, ring) in rings.iter_mut().enumerate() {
                let theta = angle_rad * (ri as f64) / (segments as f64);
                let q = Quat::from_axis_angle(axis_dir, theta);
                let radial = q.rotate_vec(radial_0);
                let pos = axis_origin + radial * r + axis_dir * h;
                let vi = mesh.add_vert_unique(
                    format!("{op_id}.r{ri}.{}", pt.id),
                    pos,
                    Origin {
                        op_id: Some(op_id.to_string()),
                        span: span.clone(),
                        parents: vec![pt.id.clone()],
                    },
                );
                ring[pi] = vi;
            }
        }
    }

    let seg_count_profile = if profile.closed { n_pts } else { n_pts - 1 };
    let mut all_faces = BTreeSet::new();

    for ri in 0..segments {
        let ri_next = if full_turn {
            (ri + 1) % segments
        } else {
            ri + 1
        };
        let mut ring_edges = BTreeSet::new();
        for pi in 0..seg_count_profile {
            let pj = (pi + 1) % n_pts;
            let a = rings[ri][pi];
            let b = rings[ri][pj];
            let c = rings[ri_next][pj];
            let d = rings[ri_next][pi];

            // Note: with +Y axis, radial_0 = +X, rotating +theta moves +X toward -Z.
            // Outward CCW when profile rises (+Y) is (a, d, c, b).
            let verts = if a == d && b == c {
                continue;
            } else if a == d {
                vec![a, c, b]
            } else if b == c {
                vec![a, d, b]
            } else {
                vec![a, d, c, b]
            };

            let fi = mesh.add_face_unique(
                format!(
                    "{op_id}.r{ri}.{}_{}",
                    profile.points[pi].id, profile.points[pj].id
                ),
                verts,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![profile.points[pi].id.clone(), profile.points[pj].id.clone()],
                },
                FaceStrength::Medium,
            );
            all_faces.insert(mesh.faces[fi].id.clone());
            if a != b {
                ring_edges.insert(mesh.edge_key_from_indices(a, b));
            }
        }
        mesh.groups
            .insert(format!("{op_id}.ring{ri}"), SelectionGroup::edges(ring_edges));
    }

    // Meridian edge groups (along revolution for each profile point)
    for (pi, pt) in profile.points.iter().enumerate() {
        if pole_vert[pi].is_some() {
            continue;
        }
        let mut mer = BTreeSet::new();
        for ri in 0..segments {
            let ri_next = if full_turn {
                (ri + 1) % segments
            } else {
                ri + 1
            };
            mer.insert(mesh.edge_key_from_indices(rings[ri][pi], rings[ri_next][pi]));
        }
        mesh.groups.insert(
            format!("{op_id}.meridian.{}", pt.id),
            SelectionGroup::edges(mer),
        );
    }

    // Optional end caps for partial revolutions of a closed profile
    if !full_turn && cap && profile.closed && n_pts >= 3 {
        let start_cap = cap_polygon_loop(
            mesh,
            &format!("{op_id}.cap_start"),
            op_id,
            &rings[0],
            false,
            span,
        );
        let mut end_loop = rings[segments].clone();
        end_loop.reverse();
        let end_cap = cap_polygon_loop(
            mesh,
            &format!("{op_id}.cap_end"),
            op_id,
            &end_loop,
            false,
            span,
        );
        mesh.groups.insert(
            format!("{op_id}.cap_start"),
            SelectionGroup::faces(start_cap),
        );
        mesh.groups
            .insert(format!("{op_id}.cap_end"), SelectionGroup::faces(end_cap));
    }

    // Check signed volume if full closed revolve; flip if inverted so user doesn't have to guess profile direction
    if full_turn && (profile.closed || (pole_vert[0].is_some() && pole_vert[n_pts - 1].is_some())) {
        let vol = signed_volume_of_faces(mesh, &all_faces);
        if vol < -EPS {
            for fid in &all_faces {
                if let Some(&fi) = mesh.face_index.get(fid) {
                    mesh.faces[fi].verts.reverse();
                }
            }
        }
    }

    mesh.groups
        .insert(format!("{op_id}.wall"), SelectionGroup::faces(all_faces));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn apply_sweep(
    mesh: &mut PolyMesh,
    op_id: &str,
    profile: &ProfileDecl,
    path: &PathDecl,
    frame_mode: &SweepFrame,
    twist_rad: f64,
    scale_start: f64,
    scale_end: f64,
    cap: bool,
    span: &Span,
) -> Result<(), String> {
    if profile.points.len() < MIN_PROFILE_POINTS {
        return Err(format!(
            "profile '{}' has {} point(s); at least {MIN_PROFILE_POINTS} authored points are required",
            profile.name,
            profile.points.len()
        ));
    }
    if path.points.len() < 2 {
        return Err(format!(
            "path '{}' has {} point(s); at least 2 points are required for sweep",
            path.name,
            path.points.len()
        ));
    }

    let m = path.points.len();
    let n_pts = profile.points.len();

    // Compute path tangents at every point
    let mut tangents = Vec::with_capacity(m);
    for i in 0..m {
        let t = if path.closed {
            let prev = path.points[(i + m - 1) % m].pos;
            let next = path.points[(i + 1) % m].pos;
            (next - prev).try_normalized().unwrap_or(Vec3::Z)
        } else if i == 0 {
            (path.points[1].pos - path.points[0].pos)
                .try_normalized()
                .unwrap_or(Vec3::Z)
        } else if i + 1 == m {
            (path.points[m - 1].pos - path.points[m - 2].pos)
                .try_normalized()
                .unwrap_or(Vec3::Z)
        } else {
            let d1 = (path.points[i].pos - path.points[i - 1].pos).normalized();
            let d2 = (path.points[i + 1].pos - path.points[i].pos).normalized();
            (d1 + d2).try_normalized().unwrap_or(d2)
        };
        tangents.push(t);
    }

    // Build cross-section frames (Bishop Rotation-Minimizing Frame or fixed up)
    let mut frames: Vec<(Vec3, Vec3)> = Vec::with_capacity(m);
    match frame_mode {
        SweepFrame::Up(up) => {
            let up_n = up.try_normalized().unwrap_or(Vec3::Y);
            for &t in &tangents {
                let ref_u = if t.dot(up_n).abs() > 0.99 {
                    if t.x.abs() < 0.9 { Vec3::X } else { Vec3::Z }
                } else {
                    up_n
                };
                let right = t.cross(ref_u).normalized();
                let binorm = right.cross(t).normalized();
                frames.push((right, binorm));
            }
        }
        SweepFrame::Rmf => {
            let (r0, b0, _) = tangents[0].orthonormal_basis();
            frames.push((r0, b0));
            for i in 1..m {
                let t_prev = tangents[i - 1];
                let t_curr = tangents[i];
                let (mut r, _) = frames[i - 1];
                // Double-reflection RMF (Wang et al. 2008) / parallel transport
                let rot_axis = t_prev.cross(t_curr);
                if rot_axis.len() > 1e-8 {
                    let ang = t_prev.angle_between(t_curr);
                    let q = Quat::from_axis_angle(rot_axis, ang);
                    r = q.rotate_vec(r);
                }
                r = (r - t_curr * r.dot(t_curr)).normalized();
                let b = t_curr.cross(r).normalized();
                frames.push((r, b));
            }
        }
    }

    // Cumulative arc length for twist/scale interpolation
    let mut arc = vec![0.0; m];
    for i in 1..m {
        arc[i] = arc[i - 1] + path.points[i].pos.dist(path.points[i - 1].pos);
    }
    let total_arc = arc[m - 1].max(EPS);

    let mut rings: Vec<Vec<usize>> = Vec::with_capacity(m);
    for i in 0..m {
        let u = arc[i] / total_arc;
        let sc = scale_start + (scale_end - scale_start) * u;
        let tw = twist_rad * u;
        let (st, ct) = tw.sin_cos();
        let (rx, by) = frames[i];
        let mut ring = Vec::with_capacity(n_pts);
        for pt in &profile.points {
            let lx = (pt.pos[0] * ct - pt.pos[1] * st) * sc;
            let ly = (pt.pos[0] * st + pt.pos[1] * ct) * sc;
            let pos = path.points[i].pos + rx * lx + by * ly;
            let vi = mesh.add_vert_unique(
                format!("{op_id}.{}.{}", path.points[i].id, pt.id),
                pos,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![path.points[i].id.clone(), pt.id.clone()],
                },
            );
            ring.push(vi);
        }
        // Record ring edge group
        let mut redges = BTreeSet::new();
        let seg_p = if profile.closed { n_pts } else { n_pts - 1 };
        for pi in 0..seg_p {
            redges.insert(mesh.edge_key_from_indices(ring[pi], ring[(pi + 1) % n_pts]));
        }
        mesh.groups.insert(
            format!("{op_id}.ring.{}", path.points[i].id),
            SelectionGroup::edges(redges),
        );
        rings.push(ring);
    }

    // Ensure 2D profile winding is CCW so sweep walls face outward
    let profile_signed_area: f64 = if profile.closed && n_pts >= 3 {
        (0..n_pts)
            .map(|i| {
                let a = profile.points[i].pos;
                let b = profile.points[(i + 1) % n_pts].pos;
                a[0] * b[1] - b[0] * a[1]
            })
            .sum::<f64>()
            * 0.5
    } else {
        1.0
    };
    let flip = profile_signed_area < 0.0;

    let path_segs = if path.closed { m } else { m - 1 };
    let prof_segs = if profile.closed { n_pts } else { n_pts - 1 };
    let mut wall_faces = BTreeSet::new();

    for i in 0..path_segs {
        let j = (i + 1) % m;
        for pi in 0..prof_segs {
            let pj = (pi + 1) % n_pts;
            let mut verts = vec![rings[i][pi], rings[i][pj], rings[j][pj], rings[j][pi]];
            if flip {
                verts.reverse();
            }
            let fi = mesh.add_face_unique(
                format!(
                    "{op_id}.{}.{}_{}",
                    path.points[i].id, profile.points[pi].id, profile.points[pj].id
                ),
                verts,
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: vec![
                        path.points[i].id.clone(),
                        profile.points[pi].id.clone(),
                        profile.points[pj].id.clone(),
                    ],
                },
                FaceStrength::Medium,
            );
            wall_faces.insert(mesh.faces[fi].id.clone());
        }
    }

    // Optional end caps for open paths with closed profiles
    if !path.closed && cap && profile.closed && n_pts >= 3 {
        let mut start_loop = rings[0].clone();
        if !flip {
            start_loop.reverse();
        }
        let start_cap = cap_polygon_loop(
            mesh,
            &format!("{op_id}.cap_start"),
            op_id,
            &start_loop,
            false,
            span,
        );
        let mut end_loop = rings[m - 1].clone();
        if flip {
            end_loop.reverse();
        }
        let end_cap = cap_polygon_loop(
            mesh,
            &format!("{op_id}.cap_end"),
            op_id,
            &end_loop,
            false,
            span,
        );
        mesh.groups.insert(
            format!("{op_id}.cap_start"),
            SelectionGroup::faces(start_cap),
        );
        mesh.groups
            .insert(format!("{op_id}.cap_end"), SelectionGroup::faces(end_cap));
    }

    mesh.groups
        .insert(format!("{op_id}.wall"), SelectionGroup::faces(wall_faces));
    Ok(())
}

/// Cap a closed loop of `>= 3` vertices using only quads/tris (no n-gons).
fn cap_polygon_loop(
    mesh: &mut PolyMesh,
    prefix: &str,
    op_id: &str,
    verts: &[usize],
    reverse: bool,
    span: &Span,
) -> BTreeSet<String> {
    let mut loop_v = verts.to_vec();
    if reverse {
        loop_v.reverse();
    }
    let mut out = BTreeSet::new();
    let n = loop_v.len();
    if n == 3 || n == 4 {
        let fi = mesh.add_face_unique(
            prefix.to_string(),
            loop_v,
            Origin {
                op_id: Some(op_id.to_string()),
                span: span.clone(),
                parents: Vec::new(),
            },
            FaceStrength::Strong,
        );
        out.insert(mesh.faces[fi].id.clone());
    } else if n > 4 {
        let center = loop_v
            .iter()
            .map(|&v| mesh.verts[v].pos)
            .fold(Vec3::ZERO, |a, b| a + b)
            / (n as f64);
        let cvi = mesh.add_vert_unique(
            format!("{prefix}.center"),
            center,
            Origin {
                op_id: Some(op_id.to_string()),
                span: span.clone(),
                parents: Vec::new(),
            },
        );
        for i in 0..n {
            let fi = mesh.add_face_unique(
                format!("{prefix}.t{i}"),
                vec![loop_v[i], loop_v[(i + 1) % n], cvi],
                Origin {
                    op_id: Some(op_id.to_string()),
                    span: span.clone(),
                    parents: Vec::new(),
                },
                FaceStrength::Strong,
            );
            out.insert(mesh.faces[fi].id.clone());
        }
    }
    out
}

fn signed_volume_of_faces(mesh: &PolyMesh, face_ids: &BTreeSet<String>) -> f64 {
    let mut vol = 0.0;
    for fid in face_ids {
        let Some(&fi) = mesh.face_index.get(fid) else {
            continue;
        };
        let f = &mesh.faces[fi];
        let p0 = mesh.verts[f.verts[0]].pos;
        for i in 1..(f.verts.len() - 1) {
            let p1 = mesh.verts[f.verts[i]].pos;
            let p2 = mesh.verts[f.verts[i + 1]].pos;
            vol += p0.dot(p1.cross(p2)) / 6.0;
        }
    }
    vol
}
