use blunder::export::expand::format_expanded_blu;
use blunder::export::gltf::build_glb_bytes;
use blunder::export::json::parse_json;
use blunder::load_and_eval_str;
use blunder::pick::{PickMode, PickOptions, PickQuery, run_pick};
use blunder::render::camera::Camera;
use blunder::render::png::{RgbaImage, decode_png, encode_png};
use blunder::render::raster::{Framebuffer, rasterize_triangle};
use blunder::render::shader::{DisplayMode, decode_id_rgb, encode_id_rgb};
use blunder::render::{RenderOptions, build_scene_data, render_asset};

const TEST_SCENE: &str = r#"
asset "pick_test" {
  tier low-poly
  category prop
}

material mat_a {
  base_color [0.3, 0.6, 0.8]
  metallic 0.1
  roughness 0.5
}

submesh main_box {
  topology closed
  material mat_a
  shading {
    normals weighted
    weight area_angle
    auto_smooth 45deg
  }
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
}

submesh front_shield {
  topology closed
  material mat_a
  # Smaller box sitting in front of main_box to create partial occlusion
  v s0 -0.25 0.2 0.70
  v s1  0.25 0.2 0.70
  v s2  0.25 0.2 0.90
  v s3 -0.25 0.2 0.90
  v u0 -0.25 0.7 0.70
  v u1  0.25 0.7 0.70
  v u2  0.25 0.7 0.90
  v u3 -0.25 0.7 0.90

  f s_bot   s0 s1 s2 s3
  f s_top   u0 u3 u2 u1
  f s_front s3 s2 u2 u3
  f s_back  s1 s0 u0 u1
  f s_right s2 s1 u1 u2
  f s_left  s0 s3 u3 u0
}
"#;

#[test]
fn png_encode_decode_lossless_roundtrip() {
    let mut img = RgbaImage::new(73, 47, [10, 20, 30, 255]);
    for y in 0..47 {
        for x in 0..73 {
            img.set_pixel(
                x,
                y,
                [((x * 7) % 256) as u8, ((y * 11) % 256) as u8, ((x ^ y) % 256) as u8, 255],
            );
        }
    }
    let bytes = encode_png(&img);
    let decoded = decode_png(&bytes).expect("PNG decode failed");
    assert_eq!(img, decoded);
}

#[test]
fn id_buffer_matches_visible_raster_pixel_for_pixel_including_occlusion() {
    let asset = load_and_eval_str("test.blu", TEST_SCENE, None).unwrap();
    let scene = build_scene_data(&asset, DisplayMode::Shaded, &[], &[], &[], None, None);
    let cam = Camera::from_preset("iso", scene.bounds, 45.0, false).unwrap();
    let (w, h) = (320, 240);
    let vp = cam.view_proj(w, h);

    let mut fb_vis = Framebuffer::new(w, h, [0, 0, 0, 255]);
    let mut fb_id = Framebuffer::new(w, h, [0, 0, 0, 255]);

    for tri in &scene.tris {
        // Visible pass paints each face with its exact 24-bit ID color
        let col = encode_id_rgb(tri.face_id_val);
        rasterize_triangle(&mut fb_vis, tri, &vp, true, true, false, |_, _, _, _| col);
        rasterize_triangle(&mut fb_id, tri, &vp, true, false, true, |_, _, _, _| [0; 4]);
    }

    let mut non_bg = 0usize;
    for y in 0..h {
        for x in 0..w {
            let vis_id = decode_id_rgb(fb_vis.color.get_pixel(x, y));
            let buf_id = fb_id.id_buf[(y as usize) * (w as usize) + (x as usize)];
            assert_eq!(
                vis_id, buf_id,
                "ID buffer mismatch at ({x}, {y}): vis={vis_id} vs id_buf={buf_id}"
            );
            if buf_id != 0 {
                non_bg += 1;
            }
        }
    }
    assert!(non_bg > 5000, "expected substantial visible geometry");
}

#[test]
fn pick_round_trip_all_modes_perspective_and_ortho() {
    let asset = load_and_eval_str("test.blu", TEST_SCENE, None).unwrap();
    let m = &asset.submesh("main_box").unwrap().evaluated;

    for ortho in [false, true] {
        let opts = RenderOptions {
            width: 400,
            height: 300,
            views: vec!["iso".to_string()],
            ortho,
            labels: true,
            ssaa: 1,
            only: vec!["main_box".to_string()],
            ..Default::default()
        };
        let rendered = render_asset(&asset, &opts, None).unwrap();
        let view = &rendered.sidecar.views[0];
        let cam = &view.camera;

        // 1. Face pick: project centroid of `top` face
        let top_fi = m.face_index["top"];
        let (fx, fy, _) = cam.project_world(m.face_centroid(top_fi), 400, 300).unwrap();
        let res_face = run_pick(
            &asset,
            Some(&rendered.sidecar),
            &PickOptions {
                query: PickQuery::Pixel(fx, fy),
                mode: Some(PickMode::Face),
                cell: None,
                radius_px: 12.0,
                only: vec!["main_box".to_string()],
                hide: Vec::new(),
                confirm_path: None,
            },
        )
        .unwrap();
        assert_eq!(res_face.candidates[0].stable_id, "top", "ortho={ortho}");

        // 2. Edge pick: project midpoint of `top.e1` (t3 -> t2)
        let p_t3 = m.verts[m.vert_index["t3"]].pos;
        let p_t2 = m.verts[m.vert_index["t2"]].pos;
        let (ex, ey, _) = cam.project_world((p_t3 + p_t2) * 0.5, 400, 300).unwrap();
        let res_edge = run_pick(
            &asset,
            Some(&rendered.sidecar),
            &PickOptions {
                query: PickQuery::Pixel(ex, ey),
                mode: Some(PickMode::Edge),
                cell: None,
                radius_px: 12.0,
                only: vec!["main_box".to_string()],
                hide: Vec::new(),
                confirm_path: None,
            },
        )
        .unwrap();
        assert_eq!(
            res_edge.candidates[0].canonical_id, "edge(t2, t3)",
            "ortho={ortho}"
        );

        // 3. Vertex pick: project visible corner `t2`
        let (vx, vy, _) = cam.project_world(p_t2, 400, 300).unwrap();
        let res_vert = run_pick(
            &asset,
            Some(&rendered.sidecar),
            &PickOptions {
                query: PickQuery::Pixel(vx, vy),
                mode: Some(PickMode::Vertex),
                cell: None,
                radius_px: 12.0,
                only: vec!["main_box".to_string()],
                hide: Vec::new(),
                confirm_path: None,
            },
        )
        .unwrap();
        assert_eq!(res_vert.candidates[0].canonical_id, "t2", "ortho={ortho}");

        // 4. Loop and Ring expansion from edge pixel
        let res_loop = run_pick(
            &asset,
            Some(&rendered.sidecar),
            &PickOptions {
                query: PickQuery::Pixel(ex, ey),
                mode: Some(PickMode::Loop),
                cell: None,
                radius_px: 12.0,
                only: vec!["main_box".to_string()],
                hide: Vec::new(),
                confirm_path: None,
            },
        )
        .unwrap();
        assert!(!res_loop.expanded_edges.is_empty());

        let res_ring = run_pick(
            &asset,
            Some(&rendered.sidecar),
            &PickOptions {
                query: PickQuery::Pixel(ex, ey),
                mode: Some(PickMode::Ring),
                cell: None,
                radius_px: 12.0,
                only: vec!["main_box".to_string()],
                hide: Vec::new(),
                confirm_path: None,
            },
        )
        .unwrap();
        assert_eq!(res_ring.expanded_edges.len(), 4, "box edge ring has 4 edges");

        // 5. Through mode hits both front and back faces along ray
        let res_through = run_pick(
            &asset,
            Some(&rendered.sidecar),
            &PickOptions {
                query: PickQuery::Pixel(fx, fy),
                mode: Some(PickMode::Through),
                cell: None,
                radius_px: 12.0,
                only: vec!["main_box".to_string()],
                hide: Vec::new(),
                confirm_path: None,
            },
        )
        .unwrap();
        assert!(res_through.candidates.len() >= 2);
    }
}

#[test]
fn alias_face_corner_resolution_unknown_suggestions_and_label_visibility() {
    let asset = load_and_eval_str("test.blu", TEST_SCENE, None).unwrap();
    let opts = RenderOptions {
        width: 600,
        height: 450,
        views: vec!["iso".to_string()],
        labels: true,
        ssaa: 1,
        ..Default::default()
    };
    let rendered = render_asset(&asset, &opts, None).unwrap();
    let view = &rendered.sidecar.views[0];
    assert!(!view.visible_aliases.is_empty());

    // 1. Every placed label pixel MUST lie strictly on a visible pixel of its own face in the ID buffer!
    for entry in &view.face_table {
        if let Some([lx, ly]) = entry.label_px {
            let decoded = decode_id_rgb(rendered.id_buffer_image.get_pixel(lx, ly));
            assert_eq!(
                decoded, entry.id_val,
                "label for {} ({:?}) placed at ({lx},{ly}) landed on ID {decoded} instead of {}",
                entry.stable_id, entry.alias, entry.id_val
            );
        }
    }

    // 2. Face-corner resolution: corner `t2` is shared by `top` (corner 2), `front` (corner 2), and `right` (corner 3)
    let find_alias = |sub: &str, fid: &str| -> String {
        view.face_table
            .iter()
            .find(|e| e.submesh == sub && e.stable_id == fid && e.labeled)
            .and_then(|e| e.alias.clone())
            .unwrap_or_else(|| panic!("expected {sub}.{fid} to be labeled"))
    };
    let al_top = find_alias("main_box", "top");
    let al_front = find_alias("main_box", "front");
    let al_right = find_alias("main_box", "right");

    // Resolve `t2` via all 3 neighboring faces -> must resolve to identical canonical vertex `t2`!
    for lbl in [
        format!("{al_top}.v2"),
        format!("{al_front}.v2"),
        format!("{al_right}.v3"),
    ] {
        let r = run_pick(
            &asset,
            Some(&rendered.sidecar),
            &PickOptions {
                query: PickQuery::Label(lbl.clone()),
                mode: None,
                cell: None,
                radius_px: 12.0,
                only: Vec::new(),
                hide: Vec::new(),
                confirm_path: None,
            },
        )
        .unwrap();
        assert_eq!(r.candidates[0].canonical_id, "t2", "from {lbl}");
    }

    // Resolve edge (t2, t3) from both `top.e1` and `front.e2` -> identical canonical edge `edge(t2, t3)`!
    for lbl in [format!("{al_top}.e1"), format!("{al_front}.e2")] {
        let r = run_pick(
            &asset,
            Some(&rendered.sidecar),
            &PickOptions {
                query: PickQuery::Label(lbl.clone()),
                mode: None,
                cell: None,
                radius_px: 12.0,
                only: Vec::new(),
                hide: Vec::new(),
                confirm_path: None,
            },
        )
        .unwrap();
        assert_eq!(r.candidates[0].canonical_id, "edge(t2, t3)", "from {lbl}");
    }

    // 3. Unknown / misread alias produces an error with visible alias suggestions
    let bad = run_pick(
        &asset,
        Some(&rendered.sidecar),
        &PickOptions {
            query: PickQuery::Label("f999.e0".to_string()),
            mode: None,
            cell: None,
            radius_px: 12.0,
            only: Vec::new(),
            hide: Vec::new(),
            confirm_path: None,
        },
    );
    let err_msg = bad.expect_err("unknown alias must error");
    assert!(err_msg.contains("visible labeled aliases nearby"));
    assert!(err_msg.contains("f1"));
}

#[test]
fn glb_structure_determinism_and_expand_roundtrip() {
    let asset = load_and_eval_str("test.blu", TEST_SCENE, None).unwrap();
    let glb1 = build_glb_bytes(&asset).unwrap();
    let glb2 = build_glb_bytes(&asset).unwrap();
    assert_eq!(glb1, glb2, "GLB must be byte-identical");
    assert_eq!(&glb1[0..4], b"glTF");
    let version = u32::from_le_bytes(glb1[4..8].try_into().unwrap());
    assert_eq!(version, 2);
    let total_len = u32::from_le_bytes(glb1[8..12].try_into().unwrap()) as usize;
    assert_eq!(total_len, glb1.len());

    // Parse embedded JSON chunk
    let json_len = u32::from_le_bytes(glb1[12..16].try_into().unwrap()) as usize;
    assert_eq!(&glb1[16..20], b"JSON");
    let json_str = std::str::from_utf8(&glb1[20..20 + json_len]).unwrap();
    let parsed = parse_json(json_str).expect("embedded glTF JSON must be valid");
    assert_eq!(
        parsed.get("asset").unwrap().get("version").unwrap().as_str(),
        Some("2.0")
    );

    // Expand round-trip produces valid parseable `.blu` with identical vertex & face counts
    let expanded = format_expanded_blu(&asset);
    let re_eval = load_and_eval_str("expanded.blu", &expanded, None).unwrap();
    assert_eq!(re_eval.submeshes.len(), asset.submeshes.len());
    for (a, b) in asset.submeshes.iter().zip(re_eval.submeshes.iter()) {
        assert_eq!(a.evaluated.verts.len(), b.evaluated.verts.len());
        assert_eq!(a.evaluated.faces.len(), b.evaluated.faces.len());
    }
}

#[test]
fn render_modes_smoke_test() {
    let asset = load_and_eval_str("test.blu", TEST_SCENE, None).unwrap();
    for mode in [
        DisplayMode::Shaded,
        DisplayMode::Wireframe,
        DisplayMode::ShadedWireframe,
        DisplayMode::Silhouette,
        DisplayMode::Matcap,
        DisplayMode::Normals,
        DisplayMode::Orientation,
        DisplayMode::Submesh,
        DisplayMode::FaceColors,
        DisplayMode::Cage,
        DisplayMode::CageEval,
    ] {
        let opts = RenderOptions {
            width: 160,
            height: 120,
            views: vec!["front".to_string(), "iso".to_string()],
            mode,
            ssaa: 1,
            floor_grid: true,
            pixel_grid: true,
            ..Default::default()
        };
        let out = render_asset(&asset, &opts, None).unwrap();
        assert_eq!(out.image.width, 320);
        assert_eq!(out.image.height, 120);
        assert_eq!(out.sidecar.views.len(), 2);
    }
}
