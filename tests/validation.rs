use blunder::check::{CheckConfig, FidelityTier, Severity};
use blunder::{LoadError, load_and_eval_str, run_check_with_tier};

/// Reusable valid hand-authored watertight tapered block (8 verts, 6 planar quads, CCW outward).
const VALID_BLOCK_GEO: &str = r#"
  v b0 -0.5 0.0 -0.5
  v b1  0.5 0.0 -0.5
  v b2  0.5 0.0  0.5
  v b3 -0.5 0.0  0.5
  v t0 -0.4 1.0 -0.4
  v t1  0.4 1.0 -0.4
  v t2  0.4 1.0  0.4
  v t3 -0.4 1.0  0.4

  f bottom b0 b1 b2 b3
  f top    t0 t3 t2 t1
  f front  b3 b2 t2 t3
  f back   b1 b0 t0 t1
  f right  b2 b1 t1 t2
  f left   b0 b3 t3 t0
"#;

fn check_codes(src: &str, tier: FidelityTier) -> Vec<String> {
    let asset = load_and_eval_str("test.blu", src, None).expect("eval should succeed");
    let rep = run_check_with_tier(&asset, Some(tier), CheckConfig::default());
    rep.diagnostics.into_iter().map(|d| d.code).collect()
}

fn check_errors(src: &str) -> Vec<String> {
    let asset = load_and_eval_str("test.blu", src, None).expect("eval should succeed");
    let rep = run_check_with_tier(&asset, Some(FidelityTier::LowPoly), CheckConfig::default());
    rep.diagnostics
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.code)
        .collect()
}

#[test]
fn passing_valid_closed_mesh_has_zero_errors() {
    let src = format!(
        "submesh hull {{\n  topology closed\n{VALID_BLOCK_GEO}\n}}"
    );
    assert!(check_errors(&src).is_empty());
}

#[test]
fn forbidden_primitives_are_rejected_at_parse() {
    for prim in ["box", "sphere", "cylinder", "torus", "plane", "capsule"] {
        let src = format!("submesh s {{\n  {prim} size=1.0\n}}");
        match load_and_eval_str("test.blu", &src, None) {
            Err(LoadError::Parse(e)) => {
                assert!(
                    e.message.contains("forbidden"),
                    "expected forbidden primitive error for {prim}, got: {}",
                    e.message
                );
            }
            _ => panic!("primitive '{prim}' should have been rejected"),
        }
    }
}

#[test]
fn e001_non_manifold_edge_broken_and_passing() {
    // 3 faces sharing edge (v0, v1)
    let broken = r#"
submesh s {
  topology open
  v v0 0 0 0
  v v1 1 0 0
  v v2 0.5 1 0
  v v3 0.5 -1 0
  v v4 0.5 0 1
  f f0 v0 v1 v2
  f f1 v1 v0 v3
  f f2 v0 v1 v4
}
"#;
    assert!(check_errors(broken).contains(&"E001".to_string()));

    // Passing: 2 faces sharing edge (v0, v1)
    let passing = r#"
submesh s {
  topology open
  v v0 0 0 0
  v v1 1 0 0
  v v2 0.5 1 0
  v v3 0.5 -1 0
  f f0 v0 v1 v2
  f f1 v1 v0 v3
}
"#;
    assert!(!check_errors(passing).contains(&"E001".to_string()));
}

#[test]
fn e002_non_manifold_vertex_broken_and_passing() {
    // Two triangles touching ONLY at vertex c (bowtie pinch)
    let broken = r#"
submesh s {
  topology open
  v c 0 0 0
  v a1 1 0 0
  v a2 1 1 0
  v b1 -1 0 0
  v b2 -1 -1 0
  f f0 c a1 a2
  f f1 c b1 b2
}
"#;
    assert!(check_errors(broken).contains(&"E002".to_string()));
}

#[test]
fn e012_boundary_edge_closed_vs_open() {
    // Missing top face on a closed submesh -> E012
    let broken = r#"
submesh s {
  topology closed
  v b0 -0.5 0 -0.5
  v b1  0.5 0 -0.5
  v b2  0.5 0  0.5
  v b3 -0.5 0  0.5
  v t0 -0.5 1 -0.5
  v t1  0.5 1 -0.5
  v t2  0.5 1  0.5
  v t3 -0.5 1  0.5
  f bottom b0 b1 b2 b3
  f front  b3 b2 t2 t3
  f back   b1 b0 t0 t1
  f right  b2 b1 t1 t2
  f left   b0 b3 t3 t0
}
"#;
    assert!(check_errors(broken).contains(&"E012".to_string()));

    // Same mesh declared `topology open` with `allow_boundary_loops 1` passes!
    let passing = broken.replace("topology closed", "topology open\n  allow_boundary_loops 1");
    assert!(check_errors(&passing).is_empty());

    // Open submesh exceeding allow_boundary_loops -> E012
    let broken_open = broken.replace("topology closed", "topology open\n  allow_boundary_loops 0");
    assert!(check_errors(&broken_open).contains(&"E012".to_string()));
}

#[test]
fn e013_inconsistent_winding_broken() {
    // Two adjacent triangles traversing shared edge (v0->v1) in the same direction
    let broken = r#"
submesh s {
  topology open
  v v0 0 0 0
  v v1 1 0 0
  v v2 0.5 1 0
  v v3 0.5 -1 0
  f f0 v0 v1 v2
  f f1 v0 v1 v3
}
"#;
    assert!(check_errors(broken).contains(&"E013".to_string()));
}

#[test]
fn e014_inverted_volume_broken() {
    // All 6 faces reversed -> consistent winding, watertight, but negative signed volume
    let broken = r#"
submesh s {
  topology closed
  v b0 -0.5 0 -0.5
  v b1  0.5 0 -0.5
  v b2  0.5 0  0.5
  v b3 -0.5 0  0.5
  v t0 -0.5 1 -0.5
  v t1  0.5 1 -0.5
  v t2  0.5 1  0.5
  v t3 -0.5 1  0.5
  f bottom b3 b2 b1 b0
  f top    t1 t2 t3 t0
  f front  t3 t2 b2 b3
  f back   t1 t0 b0 b1
  f right  t2 t1 b1 b2
  f left   t0 t3 b3 b0
}
"#;
    assert!(check_errors(broken).contains(&"E014".to_string()));
}

#[test]
fn e015_degenerate_face_and_e016_duplicate_face() {
    let broken = r#"
submesh s {
  topology open
  v a 0 0 0
  v b 1 0 0
  v c 2 0 0
  v d 0 1 0
  f degen a b c
  f ok1 a b d
  f ok2 a b d
}
"#;
    let errs = check_errors(broken);
    assert!(errs.contains(&"E015".to_string()));
    assert!(errs.contains(&"E016".to_string()));
}

#[test]
fn e017_self_folding_quad() {
    // Bowtie quad: v0(0,0) -> v1(1,1) -> v2(1,0) -> v3(0,1) crosses itself!
    let broken = r#"
submesh s {
  topology open
  v v0 0 0 0
  v v1 1 1 0
  v v2 1 0 0
  v v3 0 1 0
  f bowtie v0 v1 v2 v3
}
"#;
    assert!(check_errors(broken).contains(&"E017".to_string()));
}

#[test]
fn e007_undefined_id_and_e024_bevel_overlap() {
    let undef = r#"
submesh s {
  topology open
  v v0 0 0 0
  v v1 1 0 0
  f f0 v0 v1 missing_v
}
"#;
    match load_and_eval_str("test.blu", undef, None) {
        Err(LoadError::Eval(diags)) => assert!(diags.iter().any(|d| d.code == "E007")),
        _ => panic!("expected E007"),
    }

    let overlap = format!(
        "submesh s {{\n  topology closed\n{VALID_BLOCK_GEO}\n  b1: bevel edges(all) width=0.6 segments=1\n}}"
    );
    match load_and_eval_str("test.blu", &overlap, None) {
        Err(LoadError::Eval(diags)) => assert!(diags.iter().any(|d| d.code == "E024")),
        _ => panic!("expected E024 bevel_overlap"),
    }
}

#[test]
fn warnings_coincident_tjunction_nonplanar_sliver_unused() {
    let src = r#"
submesh s {
  topology open
  v a 0.0 0.0 0.0
  v b 1.0 0.0 0.0
  v c 1.0 1.0 0.0
  v d 0.0 1.0 0.4
  v b_dup 1.00001 0.0 0.0
  v mid 0.5 0.0 0.0
  v e 0.5 -1.0 0.0
  v sliv 0.01 0.0 0.0
  v sliv_far 0.005 10.0 0.0
  v orphan 5.0 5.0 5.0

  f warped a b c d
  f tj mid b_dup e
  f thin a sliv sliv_far
}
"#;
    let codes = check_codes(src, FidelityTier::LowPoly);
    assert!(codes.contains(&"W001".to_string()), "missing W001: {codes:?}");
    assert!(codes.contains(&"W002".to_string()), "missing W002: {codes:?}");
    assert!(codes.contains(&"W003".to_string()), "missing W003: {codes:?}");
    assert!(codes.contains(&"W004".to_string()), "missing W004: {codes:?}");
    assert!(codes.contains(&"W005".to_string()), "missing W005: {codes:?}");
}

#[test]
fn warnings_faceting_razor_sharp_shading_artifact_and_subdiv_cage() {
    // 1. Plain smooth block at production tier -> triggers W031 faceting (90deg > 12deg)
    let faceted = format!(
        "submesh s {{\n  topology closed\n  shading {{ normals smooth }}\n{VALID_BLOCK_GEO}\n}}"
    );
    let c1 = check_codes(&faceted, FidelityTier::Production);
    assert!(c1.contains(&"W031".to_string()), "missing W031: {c1:?}");

    // 2. Hard-edge block without bevels at production tier -> W032 razor_sharp_edge
    let razor = format!(
        "submesh s {{\n  topology closed\n  shading {{ normals weighted auto_smooth 45deg }}\n{VALID_BLOCK_GEO}\n}}"
    );
    let c2 = check_codes(&razor, FidelityTier::Production);
    assert!(c2.contains(&"W032".to_string()), "missing W032: {c2:?}");

    // 3. Beveled block with plain smooth normals -> W033 shading_artifact on large flat panels;
    //    switching to weighted normals + face_strength fixes W033!
    let bad_shading = format!(
        "submesh s {{\n  topology closed\n  shading {{ normals smooth }}\n{VALID_BLOCK_GEO}\n  b1: bevel edges(all) width=0.05 segments=1\n}}"
    );
    let c3 = check_codes(&bad_shading, FidelityTier::LowPoly);
    assert!(c3.contains(&"W033".to_string()), "missing W033: {c3:?}");

    let good_shading = format!(
        "submesh s {{\n  topology closed\n  shading {{ normals weighted weight area_angle }}\n{VALID_BLOCK_GEO}\n  b1: bevel edges(all) width=0.05 segments=1\n  face_strength strong faces(all) - faces(@b1.faces)\n  face_strength weak faces(@b1.faces)\n}}"
    );
    let c4 = check_codes(&good_shading, FidelityTier::LowPoly);
    assert!(!c4.contains(&"W033".to_string()), "W033 should be fixed: {c4:?}");

    // 4. Subdivision cage with dart crease and 3-valent poles -> W034 & W035
    let subdiv_warn = format!(
        "submesh s {{\n  topology closed\n{VALID_BLOCK_GEO}\n  crease edges(top.e0) weight=1.0\n  sub1: subdivide levels=1\n}}"
    );
    let c5 = check_codes(&subdiv_warn, FidelityTier::LowPoly);
    assert!(c5.contains(&"W034".to_string()), "missing W034: {c5:?}");
    assert!(c5.contains(&"W035".to_string()), "missing W035: {c5:?}");
}

#[test]
fn w006_self_intersection_detected() {
    // Two disconnected triangles piercing each other in the same submesh
    let src = r#"
submesh s {
  topology open
  v a0 -1 0 0
  v a1  1 0 0
  v a2  0 2 0
  v b0  0 0.5 -1
  v b1  0 0.5  1
  v b2  0 1.5  0
  f f0 a0 a1 a2
  f f1 b0 b1 b2
}
"#;
    let codes = check_codes(src, FidelityTier::LowPoly);
    assert!(codes.contains(&"W006".to_string()), "missing W006: {codes:?}");
}
