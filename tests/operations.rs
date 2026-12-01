use blunder::check::{CheckConfig, FidelityTier, Severity};
use blunder::dsl::FalloffCurve;
use blunder::export::gltf::build_glb_bytes;
use blunder::ops::transform::eval_falloff_curve;
use blunder::{load_and_eval_str, run_check_with_tier};

const BLOCK_GEO: &str = r#"
  v b0 -0.5 0.0 -0.5
  v b1  0.5 0.0 -0.5
  v b2  0.5 0.0  0.5
  v b3 -0.5 0.0  0.5
  v t0 -0.5 1.0 -0.5
  v t1  0.5 1.0 -0.5
  v t2  0.5 1.0  0.5
  v t3 -0.5 1.0  0.5

  f bottom b0 b1 b2 b3
  f top    t0 t3 t2 t1
  f front  b3 b2 t2 t3
  f back   b1 b0 t0 t1
  f right  b2 b1 t1 t2
  f left   b0 b3 t3 t0
"#;

fn assert_valid_closed(src: &str) {
    let asset = load_and_eval_str("test.blu", src, None).expect("eval failed");
    let rep = run_check_with_tier(&asset, Some(FidelityTier::LowPoly), CheckConfig::default());
    let errs: Vec<_> = rep
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errs.is_empty(), "unexpected validation errors: {errs:#?}");
}

#[test]
fn milestone1_console_example_is_valid_watertight_and_deterministic() {
    let src = r#"
asset "armored_console" {
  tier production
  category prop
}

material chassis_steel {
  base_color [0.20, 0.23, 0.27]
  metallic 0.45
  roughness 0.38
}

submesh hull {
  topology closed
  material chassis_steel
  shading {
    normals weighted
    weight area_angle
    auto_smooth 45deg
  }

  v m_bb  0.00  0.00 -0.15
  v m_fb  0.00  0.00  0.15
  v m_fk  0.00  0.08  0.15
  v m_bk  0.00  0.08 -0.15
  v m_ft  0.00  0.24  0.00
  v m_bt  0.00  0.24 -0.15

  v r_bb  0.22  0.00 -0.15
  v r_fb  0.20  0.00  0.15
  v r_fk  0.20  0.08  0.15
  v r_bk  0.22  0.08 -0.15
  v r_ft  0.17  0.24  0.00
  v r_bt  0.18  0.24 -0.15

  f bottom       m_bb r_bb r_fb m_fb
  f front_lip    m_fb r_fb r_fk m_fk
  f front_slope  m_fk r_fk r_ft m_ft
  f top          m_ft r_ft r_bt m_bt
  f back_upper   m_bt r_bt r_bk m_bk
  f back_lower   m_bk r_bk r_bb m_bb
  f side_lower   r_bb r_bk r_fk r_fb
  f side_upper   r_bk r_bt r_ft r_fk

  mir_x: mirror plane=x
  ext_cowl: extrude faces([top, mir_x.m.top]) dist=0.035
  move faces(@ext_cowl.caps) delta=[0.0, 0.0, -0.015]
  scale faces(@ext_cowl.caps) factor=[0.90, 1.0, 0.88] pivot=center
  ins_screen: inset faces([front_slope, mir_x.m.front_slope]) amount=0.022 mode=region
  move faces(@ins_screen.inner) along=normal dist=-0.018 mode=average
  rotate faces(@ins_screen.inner) axis=x angle=-8deg pivot=center
  bev_hull: bevel edges(where(edges, angle > 25deg)) width=0.005 segments=2 profile=0.5
  face_strength strong faces(all) - faces(@bev_hull.faces)
  face_strength weak   faces(@bev_hull.faces)
}
"#;
    assert_valid_closed(src);
    let a1 = load_and_eval_str("console.blu", src, None).unwrap();
    let a2 = load_and_eval_str("console.blu", src, None).unwrap();
    assert_eq!(a1.geometry_hash, a2.geometry_hash);
    assert_eq!(build_glb_bytes(&a1).unwrap(), build_glb_bytes(&a2).unwrap());
}

#[test]
fn bevel_segments_1_2_3_and_vertex_bevel_are_manifold() {
    for segs in [1usize, 2, 3, 4] {
        for prof in [0.0, 0.5, 1.0] {
            let src = format!(
                "submesh s {{\n  topology closed\n{BLOCK_GEO}\n  b: bevel edges(all) width=0.08 segments={segs} profile={prof}\n}}"
            );
            assert_valid_closed(&src);
        }
    }
    // Partial edge bevel (single edge + ring)
    let partial = format!(
        "submesh s {{\n  topology closed\n{BLOCK_GEO}\n  b: bevel edges(top.e0) width=0.08 segments=2 profile=0.5\n}}"
    );
    assert_valid_closed(&partial);

    // Vertex bevel
    let vbev = format!(
        "submesh s {{\n  topology closed\n{BLOCK_GEO}\n  vb: bevel verts(t0) width=0.12 segments=1\n}}"
    );
    assert_valid_closed(&vbev);
}

#[test]
fn extrude_inset_loop_cut_bridge_weld() {
    // Extrude + Inset + Loop cut
    let src = format!(
        "submesh s {{\n  topology closed\n{BLOCK_GEO}\n  e1: extrude faces(top) dist=0.5\n  c1: loop_cut edges(e1.side.top.e0) cuts=2 offset=0.0\n  i1: inset faces(@e1.caps) amount=0.1 depth=-0.05\n}}"
    );
    assert_valid_closed(&src);

    // Bridge between two parallel open rings
    let bridge_src = r#"
submesh tube {
  topology open
  allow_boundary_loops 2
  v a0 -0.5 0 -0.5
  v a1  0.5 0 -0.5
  v a2  0.5 0  0.5
  v a3 -0.5 0  0.5
  v b0 -0.5 0.2 -0.5
  v b1  0.5 0.2 -0.5
  v b2  0.5 0.2  0.5
  v b3 -0.5 0.2  0.5
  f r1_0 a0 a1 b1 b0
  f r1_1 a1 a2 b2 b1
  f r1_2 a2 a3 b3 b2
  f r1_3 a3 a0 b0 b3

  v c0 -0.5 0.8 -0.5
  v c1  0.5 0.8 -0.5
  v c2  0.5 0.8  0.5
  v c3 -0.5 0.8  0.5
  v d0 -0.5 1.0 -0.5
  v d1  0.5 1.0 -0.5
  v d2  0.5 1.0  0.5
  v d3 -0.5 1.0  0.5
  f r2_0 c0 c1 d1 d0
  f r2_1 c1 c2 d2 d1
  f r2_2 c2 c3 d3 d2
  f r2_3 c3 c0 d0 d3

  br: bridge edges(loop(edge(b0, b1))) edges(loop(edge(c0, c1))) segments=3 interp=smooth
}
"#;
    assert_valid_closed(bridge_src);

    // Weld coincident vertices on two touching quads
    let weld_src = r#"
submesh s {
  topology open
  v a0 0 0 0
  v a1 1 0 0
  v a2 1 1 0
  v a3 0 1 0
  v b0 1.00001 0 0
  v b1 2 0 0
  v b2 2 1 0
  v b3 1.00001 1 0
  f q0 a0 a1 a2 a3
  f q1 b0 b1 b2 b3
  w1: weld verts(all) distance=0.001
}
"#;
    let a = load_and_eval_str("weld.blu", weld_src, None).unwrap();
    assert_eq!(a.submeshes[0].evaluated.verts.len(), 6);
}

#[test]
fn subdivide_with_creases_preserves_sharp_edges() {
    let smooth_src = format!(
        "submesh s {{\n  topology closed\n{BLOCK_GEO}\n  sub1: subdivide levels=2\n}}"
    );
    let creased_src = format!(
        "submesh s {{\n  topology closed\n{BLOCK_GEO}\n  crease edges(top) weight=1.0\n  sub1: subdivide levels=2\n}}"
    );
    assert_valid_closed(&smooth_src);
    assert_valid_closed(&creased_src);

    let a_smooth = load_and_eval_str("s.blu", &smooth_src, None).unwrap();
    let a_crease = load_and_eval_str("c.blu", &creased_src, None).unwrap();
    // Creased top ring stays at y = 1.0; uncreased top shrinks down toward center
    let max_y_smooth = a_smooth.submeshes[0].evaluated.aabb().max.y;
    let max_y_crease = a_crease.submeshes[0].evaluated.aabb().max.y;
    assert!(max_y_crease > max_y_smooth + 0.05);
    assert!((max_y_crease - 1.0).abs() < 1e-6);
}

#[test]
fn revolve_2_point_profile_and_sweep_rmf() {
    // 2-point profile (minimum allowed by MIN_PROFILE_POINTS = 2) -> open tapered cone frustum
    let rev_src = r#"
profile frustum {
  p0 [0.4, 0.0]
  p1 [0.2, 0.8]
  closed false
}
submesh s {
  topology open
  rev1: revolve profile=frustum axis=y segments=16 angle=360deg
}
"#;
    assert_valid_closed(rev_src);

    // Closed profile revolve with axis poles -> watertight closed solid
    let rev_closed = r#"
profile vase {
  p0 [0.0, 0.0]
  p1 [0.3, 0.0]
  p2 [0.4, 0.4]
  p3 [0.2, 0.8]
  p4 [0.0, 0.8]
  closed false
}
submesh s {
  topology closed
  rev1: revolve profile=vase axis=y segments=24 angle=360deg
}
"#;
    assert_valid_closed(rev_closed);

    // Curved 3D pipe sweep with Bishop RMF
    let sweep_src = r#"
profile oct {
  p0 [ 0.05,  0.00]
  p1 [ 0.035, 0.035]
  p2 [ 0.00,  0.05]
  p3 [-0.035, 0.035]
  p4 [-0.05,  0.00]
  p5 [-0.035,-0.035]
  p6 [ 0.00, -0.05]
  p7 [ 0.035,-0.035]
  closed true
}
path bend {
  t0 [0.0, 0.0, 0.0]
  t1 [0.0, 0.3, 0.0]
  t2 [0.2, 0.5, 0.1]
  t3 [0.5, 0.5, 0.3]
}
submesh pipe {
  topology closed
  sw1: sweep profile=oct path=bend frame=rmf cap=true
}
"#;
    assert_valid_closed(sweep_src);
}

#[test]
fn lattice_undeformed_is_byte_identical_for_both_interpolations() {
    let base_src = format!(
        "submesh s {{\n  topology closed\n{BLOCK_GEO}\n  c1: loop_cut edges(front.e1) cuts=3\n}}"
    );
    let base = load_and_eval_str("base.blu", &base_src, None).unwrap();
    let base_glb = build_glb_bytes(&base).unwrap();

    for interp in ["linear", "bspline"] {
        let lat_src = format!(
            "submesh s {{\n  topology closed\n{BLOCK_GEO}\n  c1: loop_cut edges(front.e1) cuts=3\n  lat1: lattice {{\n    target all\n    res [4, 4, 4]\n    interp {interp}\n    fit bounds pad=0.05\n  }}\n}}"
        );
        let with_lat = load_and_eval_str("lat.blu", &lat_src, None).unwrap();
        let with_lat_glb = build_glb_bytes(&with_lat).unwrap();
        assert_eq!(
            base.geometry_hash, with_lat.geometry_hash,
            "undeformed {interp} lattice changed geometry hash"
        );
        assert_eq!(
            base_glb, with_lat_glb,
            "undeformed {interp} lattice did not produce byte-identical GLB"
        );
    }

    // Verify deformed lattice actually moves geometry and stays valid
    let deformed = format!(
        "submesh s {{\n  topology closed\n{BLOCK_GEO}\n  c1: loop_cut edges(front.e1) cuts=3\n  lat1: lattice {{\n    target all\n    res [3, 3, 3]\n    interp bspline\n    fit bounds\n    scale lat1[*, 2, *] factor=[0.5, 1.0, 0.5] pivot=center\n  }}\n}}"
    );
    assert_valid_closed(&deformed);
    let a_def = load_and_eval_str("def.blu", &deformed, None).unwrap();
    assert_ne!(a_def.geometry_hash, base.geometry_hash);
}

#[test]
fn proportional_editing_falloff_curves_and_connected_only() {
    let r = 2.0;
    let eps = 1e-9;

    // Verify all 6 curves at 0, r/2, and r
    let expected = [
        (FalloffCurve::Smooth, 1.0, 0.5, 0.0),
        (FalloffCurve::Sphere, 1.0, (0.75f64).sqrt(), 0.0),
        (FalloffCurve::Root, 1.0, (0.5f64).sqrt(), 0.0),
        (FalloffCurve::Linear, 1.0, 0.5, 0.0),
        (FalloffCurve::Sharp, 1.0, 0.25, 0.0),
        (FalloffCurve::Constant, 1.0, 1.0, 1.0),
    ];
    for (curve, at0, athalf, atr) in expected {
        assert!((eval_falloff_curve(curve, 0.0, r) - at0).abs() < eps);
        assert!((eval_falloff_curve(curve, r * 0.5, r) - athalf).abs() < eps);
        assert!((eval_falloff_curve(curve, r, r) - atr).abs() < eps);
        assert_eq!(eval_falloff_curve(curve, r + 0.01, r), 0.0);
    }

    // Two disconnected quads placed 0.1m apart; move one with radius=1.0:
    // connected=true MUST NOT touch the second quad; connected=false MUST move it!
    let make_src = |connected: bool| {
        format!(
            r#"
submesh s {{
  topology open
  v a0 0.0 0.0 0.0
  v a1 0.5 0.0 0.0
  v a2 0.5 0.5 0.0
  v a3 0.0 0.5 0.0

  v b0 0.6 0.0 0.0
  v b1 1.1 0.0 0.0
  v b2 1.1 0.5 0.0
  v b3 0.6 0.5 0.0

  f qa a0 a1 a2 a3
  f qb b0 b1 b2 b3

  m1: move verts(a1) delta=[0.0, 0.0, 1.0] falloff=(radius=1.0, curve=linear, connected={connected})
}}
"#
        )
    };

    let a_conn = load_and_eval_str("c.blu", &make_src(true), None).unwrap();
    let m_conn = &a_conn.submeshes[0].evaluated;
    // Connected vertex a0 (dist 0.5) moves by 0.5; disconnected b0 (dist 0.1!) MUST stay at z=0.0!
    assert!((m_conn.verts[m_conn.vert_index["a0"]].pos.z - 0.5).abs() < 1e-6);
    assert_eq!(m_conn.verts[m_conn.vert_index["b0"]].pos.z, 0.0);
    assert_eq!(m_conn.verts[m_conn.vert_index["b1"]].pos.z, 0.0);

    let a_eucl = load_and_eval_str("e.blu", &make_src(false), None).unwrap();
    let m_eucl = &a_eucl.submeshes[0].evaluated;
    // With connected=false, b0 is at Euclidean distance 0.1 -> weight 0.9 -> z = 0.9!
    assert!((m_eucl.verts[m_eucl.vert_index["b0"]].pos.z - 0.9).abs() < 1e-6);
}

#[test]
fn component_transforms_scale_flatten_slide_align_keep_ids_stable() {
    let src = format!(
        r#"
submesh s {{
  topology closed
{BLOCK_GEO}
  # Tilt top face then flatten it back with scale 0 along Y and align
  rotate faces(top) axis=x angle=15deg pivot=center
  scale faces(top) factor=[1.0, 0.0, 1.0] pivot=center
  align faces(top) plane=y offset=1.2
  slide edges(top.e0) amount=0.1 dir=[0, -1, 0]
}}
"#
    );
    let a = load_and_eval_str("xform.blu", &src, None).unwrap();
    let m = &a.submeshes[0].evaluated;
    // All original IDs preserved
    assert!(m.face_index.contains_key("top"));
    assert!(m.vert_index.contains_key("t0"));
    assert!(m.vert_index.contains_key("t1"));
    // t2 and t3 stayed at y=1.2; t0 and t1 slid down slightly along -Y
    assert!((m.verts[m.vert_index["t2"]].pos.y - 1.2).abs() < 1e-6);
    assert!(m.verts[m.vert_index["t0"]].pos.y < 1.2);
}
