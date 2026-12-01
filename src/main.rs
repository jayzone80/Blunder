//! `blunder` CLI: `build`, `check`, `render`, `pick`, `info`, `expand`.
//! Stable exit codes: 0 = ok, 1 = validation/pick error, 2 = parse/usage error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use blunder::check::{CheckConfig, CheckReport, FidelityTier};
use blunder::export::expand::format_expanded_blu;
use blunder::export::gltf::{write_glb, write_gltf_separate};
use blunder::export::json::JsonValue;
use blunder::info::compute_asset_info;
use blunder::math::Vec3;
use blunder::pick::{PickMode, PickOptions, PickQuery, run_pick};
use blunder::render::camera::Camera;
use blunder::render::png::RgbaImage;
use blunder::render::shader::DisplayMode;
use blunder::render::sidecar::{RenderSidecar, load_saved_cameras, save_named_camera};
use blunder::render::{CompareMode, RenderOptions, render_asset};
use blunder::{LoadError, load_and_eval, run_check_with_tier};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_help();
        return ExitCode::SUCCESS;
    }
    if matches!(args[0].as_str(), "-V" | "--version") {
        println!("blunder 0.1.0");
        return ExitCode::SUCCESS;
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];

    let code = match cmd {
        "build" => cmd_build(rest),
        "check" => cmd_check(rest),
        "render" => cmd_render(rest),
        "pick" => cmd_pick(rest),
        "info" => cmd_info(rest),
        "expand" => cmd_expand(rest),
        other => {
            eprintln!("error: unknown subcommand '{other}'\n");
            print_help();
            2
        }
    };
    ExitCode::from(code)
}

fn print_help() {
    println!(
        "blunder 0.1.0 — LLM-first 3D modeling toolchain\n\n\
USAGE:\n  blunder <command> <file.blu> [options]\n\n\
COMMANDS:\n  \
build    Compile .blu to .glb (default) or .gltf+.bin\n  \
check    Validate cage and evaluated mesh (errors + configurable warnings)\n  \
render   Render diagnostic PNGs, multi-view grids, labels, ID buffers, and reference comparisons\n  \
pick     Translate render aliases (`f3.e1`), pixels, rects, lassos, or rays into stable DSL refs\n  \
info     Print topology, geometry, bounds, genus, and fidelity budget statistics\n  \
expand   Evaluate the operation stack (optionally `--until <op>`) into explicit .blu geometry\n\n\
EXIT CODES:\n  0 = ok, 1 = validation/pick error, 2 = parse/usage error"
    );
}

fn handle_load_error(err: LoadError, json: bool) -> u8 {
    match err {
        LoadError::Io(msg) => {
            emit_error("E000", "io_error", &msg, json);
            2
        }
        LoadError::Parse(pe) => {
            if json {
                let mut m = BTreeMap::new();
                m.insert("ok".to_string(), false.into());
                m.insert("code".to_string(), "P001".into());
                m.insert("message".to_string(), pe.message.into());
                m.insert("file".to_string(), pe.span.file.into());
                m.insert("line".to_string(), pe.span.line.into());
                m.insert("col".to_string(), pe.span.col.into());
                if let Some(h) = pe.hint {
                    m.insert("hint".to_string(), h.into());
                }
                println!("{}", JsonValue::Object(m).to_string_pretty());
            } else {
                eprintln!("{pe}");
            }
            2
        }
        LoadError::Eval(diags) => {
            let report = CheckReport { diagnostics: diags };
            if json {
                println!("{}", report.to_json().to_string_pretty());
            } else {
                eprint!("{}", report.format_text());
            }
            1
        }
    }
}

fn emit_error(code: &str, slug: &str, msg: &str, json: bool) {
    if json {
        let mut m = BTreeMap::new();
        m.insert("ok".to_string(), false.into());
        m.insert("code".to_string(), code.into());
        m.insert("slug".to_string(), slug.into());
        m.insert("message".to_string(), msg.into());
        println!("{}", JsonValue::Object(m).to_string_pretty());
    } else {
        eprintln!("error[{code}] {slug}: {msg}");
    }
}

fn next_arg<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_csv_f64<const N: usize>(s: &str, flag: &str) -> Result<[f64; N], String> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != N {
        return Err(format!("{flag} expects {N} comma-separated numbers, got '{s}'"));
    }
    let mut out = [0.0; N];
    for (i, p) in parts.iter().enumerate() {
        out[i] = p
            .parse::<f64>()
            .map_err(|_| format!("invalid number '{p}' in {flag}"))?;
    }
    Ok(out)
}

fn parse_csv_strings(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(String::from)
        .collect()
}

// ============================================================================
// BUILD
// ============================================================================

fn cmd_build(args: &[String]) -> u8 {
    let mut input: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut format = "glb".to_string();
    let mut allow_invalid = false;
    let mut json = false;
    let mut tier_override = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => match next_arg(args, &mut i, "-o") {
                Ok(v) => out_path = Some(PathBuf::from(v)),
                Err(e) => {
                    emit_error("U001", "usage", &e, json);
                    return 2;
                }
            },
            "--format" => match next_arg(args, &mut i, "--format") {
                Ok(v) => format = v.to_ascii_lowercase(),
                Err(e) => {
                    emit_error("U001", "usage", &e, json);
                    return 2;
                }
            },
            "--allow-invalid" => allow_invalid = true,
            "--json" => json = true,
            "--fidelity" => match next_arg(args, &mut i, "--fidelity")
                .and_then(FidelityTier::parse)
            {
                Ok(t) => tier_override = Some(t),
                Err(e) => {
                    emit_error("U001", "usage", &e, json);
                    return 2;
                }
            },
            s if s.starts_with('-') => {
                emit_error("U001", "usage", &format!("unknown flag '{s}' for build"), json);
                return 2;
            }
            pos => input = Some(PathBuf::from(pos)),
        }
        i += 1;
    }

    let Some(inp) = input else {
        emit_error("U001", "usage", "usage: blunder build <file.blu> [-o out.glb] [--format glb|gltf] [--allow-invalid] [--json]", json);
        return 2;
    };

    let asset = match load_and_eval(&inp, None) {
        Ok(a) => a,
        Err(e) => return handle_load_error(e, json),
    };

    let report = run_check_with_tier(&asset, tier_override, CheckConfig::default());
    if report.has_errors() && !allow_invalid {
        if json {
            println!("{}", report.to_json().to_string_pretty());
        } else {
            eprint!("{}", report.format_text());
            eprintln!("build aborted due to validation errors (pass --allow-invalid to override)");
        }
        return 1;
    }

    let out = out_path.unwrap_or_else(|| {
        if format == "gltf" {
            inp.with_extension("gltf")
        } else {
            inp.with_extension("glb")
        }
    });
    let is_gltf = format == "gltf"
        || out.extension().and_then(|e| e.to_str()) == Some("gltf");

    let write_res = if is_gltf {
        write_gltf_separate(&asset, &out)
    } else {
        write_glb(&asset, &out)
    };
    if let Err(e) = write_res {
        emit_error("E000", "export_error", &e, json);
        return 1;
    }

    let info = compute_asset_info(&asset, tier_override);
    if json {
        let mut m = BTreeMap::new();
        m.insert("ok".to_string(), true.into());
        m.insert("output".to_string(), out.display().to_string().into());
        m.insert("geometry_hash".to_string(), asset.geometry_hash.into());
        m.insert("total_tris".to_string(), info.total_eval_tris.into());
        m.insert("errors".to_string(), report.error_count().into());
        m.insert("warnings".to_string(), report.warning_count().into());
        println!("{}", JsonValue::Object(m).to_string_pretty());
    } else {
        println!(
            "built {} ({} tris, {} warning(s), hash {})",
            out.display(),
            info.total_eval_tris,
            report.warning_count(),
            &asset.geometry_hash[..12]
        );
    }
    0
}

// ============================================================================
// CHECK
// ============================================================================

fn cmd_check(args: &[String]) -> u8 {
    let mut input: Option<PathBuf> = None;
    let mut json = false;
    let mut tier_override = None;
    let mut cfg = CheckConfig::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--fidelity" => match next_arg(args, &mut i, "--fidelity")
                .and_then(FidelityTier::parse)
            {
                Ok(t) => tier_override = Some(t),
                Err(e) => {
                    emit_error("U001", "usage", &e, json);
                    return 2;
                }
            },
            "--coincident-tol" => match next_arg(args, &mut i, "--coincident-tol")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => cfg.coincident_tol = v,
                Err(e) => {
                    emit_error("U001", "usage", &e, json);
                    return 2;
                }
            },
            "--non-planar-deg" => match next_arg(args, &mut i, "--non-planar-deg")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => cfg.non_planar_deg = v,
                Err(e) => {
                    emit_error("U001", "usage", &e, json);
                    return 2;
                }
            },
            "--sliver-angle" => match next_arg(args, &mut i, "--sliver-angle")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => cfg.sliver_min_angle_deg = v,
                Err(e) => {
                    emit_error("U001", "usage", &e, json);
                    return 2;
                }
            },
            "--faceting-deg" => match next_arg(args, &mut i, "--faceting-deg")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => cfg.faceting_deg_override = Some(v),
                Err(e) => {
                    emit_error("U001", "usage", &e, json);
                    return 2;
                }
            },
            "--shading-dev-deg" => match next_arg(args, &mut i, "--shading-dev-deg")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => cfg.shading_deviation_deg = v,
                Err(e) => {
                    emit_error("U001", "usage", &e, json);
                    return 2;
                }
            },
            "--no-self-intersections" => cfg.check_self_intersections = false,
            s if s.starts_with('-') => {
                emit_error("U001", "usage", &format!("unknown flag '{s}' for check"), json);
                return 2;
            }
            pos => input = Some(PathBuf::from(pos)),
        }
        i += 1;
    }

    let Some(inp) = input else {
        emit_error("U001", "usage", "usage: blunder check <file.blu> [--fidelity tier] [--json]", json);
        return 2;
    };

    let asset = match load_and_eval(&inp, None) {
        Ok(a) => a,
        Err(e) => return handle_load_error(e, json),
    };

    let report = run_check_with_tier(&asset, tier_override, cfg);
    if json {
        println!("{}", report.to_json().to_string_pretty());
    } else {
        print!("{}", report.format_text());
    }
    if report.has_errors() { 1 } else { 0 }
}

// ============================================================================
// RENDER
// ============================================================================

fn cmd_render(args: &[String]) -> u8 {
    let mut input: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut id_buffer_path: Option<PathBuf> = None;
    let mut ref_path: Option<PathBuf> = None;
    let mut camera_name: Option<String> = None;
    let mut save_camera_name: Option<String> = None;
    let mut json = false;
    let mut opts = RenderOptions::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => match next_arg(args, &mut i, "-o") {
                Ok(v) => out_path = Some(PathBuf::from(v)),
                Err(e) => return usage_err(&e, json),
            },
            "--view" | "--views" => match next_arg(args, &mut i, "--views") {
                Ok(v) => opts.views = parse_csv_strings(v),
                Err(e) => return usage_err(&e, json),
            },
            "--mode" => match next_arg(args, &mut i, "--mode").and_then(DisplayMode::parse) {
                Ok(m) => opts.mode = m,
                Err(e) => return usage_err(&e, json),
            },
            "--width" => match next_arg(args, &mut i, "--width")
                .and_then(|v| v.parse::<u32>().map_err(|e| e.to_string()))
            {
                Ok(v) => opts.width = v.max(64),
                Err(e) => return usage_err(&e, json),
            },
            "--height" => match next_arg(args, &mut i, "--height")
                .and_then(|v| v.parse::<u32>().map_err(|e| e.to_string()))
            {
                Ok(v) => opts.height = v.max(64),
                Err(e) => return usage_err(&e, json),
            },
            "--size" | "--res" => match next_arg(args, &mut i, "--size") {
                Ok(v) => {
                    if let Some((ws, hs)) = v.split_once('x')
                        && let (Ok(w), Ok(h)) = (ws.parse::<u32>(), hs.parse::<u32>())
                    {
                        opts.width = w.max(64);
                        opts.height = h.max(64);
                    } else {
                        return usage_err("--size expects WxH (e.g. 800x600)", json);
                    }
                }
                Err(e) => return usage_err(&e, json),
            },
            "--yaw" => match next_arg(args, &mut i, "--yaw")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => opts.yaw_deg = Some(v),
                Err(e) => return usage_err(&e, json),
            },
            "--pitch" => match next_arg(args, &mut i, "--pitch")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => opts.pitch_deg = Some(v),
                Err(e) => return usage_err(&e, json),
            },
            "--distance" => match next_arg(args, &mut i, "--distance")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => opts.distance = Some(v),
                Err(e) => return usage_err(&e, json),
            },
            "--target" => match next_arg(args, &mut i, "--target")
                .and_then(|v| parse_csv_f64::<3>(v, "--target"))
            {
                Ok(a) => opts.target = Some(Vec3::from_array(a)),
                Err(e) => return usage_err(&e, json),
            },
            "--fov" => match next_arg(args, &mut i, "--fov")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => opts.fov_deg = v.clamp(5.0, 140.0),
                Err(e) => return usage_err(&e, json),
            },
            "--offset" => match next_arg(args, &mut i, "--offset")
                .and_then(|v| parse_csv_f64::<2>(v, "--offset"))
            {
                Ok(a) => opts.screen_offset = a,
                Err(e) => return usage_err(&e, json),
            },
            "--ortho" => opts.ortho = true,
            "--perspective" => opts.ortho = false,
            "--labels" => opts.labels = true,
            "--max-labels" => match next_arg(args, &mut i, "--max-labels")
                .and_then(|v| v.parse::<usize>().map_err(|e| e.to_string()))
            {
                Ok(v) => opts.max_labels = v,
                Err(e) => return usage_err(&e, json),
            },
            "--aa" => match next_arg(args, &mut i, "--aa")
                .and_then(|v| v.parse::<u32>().map_err(|e| e.to_string()))
            {
                Ok(v) => opts.ssaa = v.clamp(1, 2),
                Err(e) => return usage_err(&e, json),
            },
            "--bg" => match next_arg(args, &mut i, "--bg")
                .and_then(|v| parse_csv_f64::<3>(v, "--bg"))
            {
                Ok(c) => {
                    opts.bg = [
                        c[0].clamp(0.0, 255.0) as u8,
                        c[1].clamp(0.0, 255.0) as u8,
                        c[2].clamp(0.0, 255.0) as u8,
                        255,
                    ]
                }
                Err(e) => return usage_err(&e, json),
            },
            "--floor-grid" => opts.floor_grid = true,
            "--no-axis-gizmo" => opts.axis_gizmo = false,
            "--axis-gizmo" => opts.axis_gizmo = true,
            "--pixel-grid" => opts.pixel_grid = true,
            "--normal-needles" => opts.normal_needles = true,
            "--show-lattice" => match next_arg(args, &mut i, "--show-lattice") {
                Ok(v) => opts.show_lattice = Some(v.to_string()),
                Err(e) => return usage_err(&e, json),
            },
            "--falloff-op" => match next_arg(args, &mut i, "--falloff-op") {
                Ok(v) => {
                    opts.falloff_op = Some(v.to_string());
                    opts.mode = DisplayMode::Falloff;
                }
                Err(e) => return usage_err(&e, json),
            },
            "--only" => match next_arg(args, &mut i, "--only") {
                Ok(v) => opts.only = parse_csv_strings(v),
                Err(e) => return usage_err(&e, json),
            },
            "--hide" => match next_arg(args, &mut i, "--hide") {
                Ok(v) => opts.hide = parse_csv_strings(v),
                Err(e) => return usage_err(&e, json),
            },
            "--focus" => match next_arg(args, &mut i, "--focus") {
                Ok(v) => opts.focus = parse_csv_strings(v),
                Err(e) => return usage_err(&e, json),
            },
            "--id-buffer" => match next_arg(args, &mut i, "--id-buffer") {
                Ok(v) => id_buffer_path = Some(PathBuf::from(v)),
                Err(e) => return usage_err(&e, json),
            },
            "--reference" => match next_arg(args, &mut i, "--reference") {
                Ok(v) => ref_path = Some(PathBuf::from(v)),
                Err(e) => return usage_err(&e, json),
            },
            "--compare" => match next_arg(args, &mut i, "--compare").and_then(CompareMode::parse) {
                Ok(m) => opts.compare = m,
                Err(e) => return usage_err(&e, json),
            },
            "--overlay-opacity" => match next_arg(args, &mut i, "--overlay-opacity")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => opts.overlay_opacity = v.clamp(0.0, 1.0),
                Err(e) => return usage_err(&e, json),
            },
            "--camera" => match next_arg(args, &mut i, "--camera") {
                Ok(v) => camera_name = Some(v.to_string()),
                Err(e) => return usage_err(&e, json),
            },
            "--save-camera" => match next_arg(args, &mut i, "--save-camera") {
                Ok(v) => save_camera_name = Some(v.to_string()),
                Err(e) => return usage_err(&e, json),
            },
            "--json" => json = true,
            s if s.starts_with('-') => {
                return usage_err(&format!("unknown flag '{s}' for render"), json);
            }
            pos => input = Some(PathBuf::from(pos)),
        }
        i += 1;
    }

    let Some(inp) = input else {
        return usage_err(
            "usage: blunder render <file.blu> -o out.png [--views front,right,top,iso] [--mode shaded|wireframe|matcap|...] [--labels]",
            json,
        );
    };

    let asset = match load_and_eval(&inp, None) {
        Ok(a) => a,
        Err(e) => return handle_load_error(e, json),
    };

    // Load named camera preset if requested
    if let Some(ref cname) = camera_name {
        let saved = load_saved_cameras(&inp);
        if let Some(cam) = saved.get(cname) {
            opts.camera_override = Some(cam.clone());
        } else if let Some(cdecl) = asset.cameras.get(cname) {
            let mut cam = Camera::auto_frame(
                cdecl.yaw_deg,
                cdecl.pitch_deg,
                blunder::render::build_scene_data(&asset, opts.mode, &opts.only, &opts.hide, &[], None, None).bounds,
                cdecl.fov_deg,
                cdecl.ortho,
            );
            if let Some(d) = cdecl.distance {
                cam.distance = d;
            }
            if let Some(t) = cdecl.target {
                cam.target = t;
            }
            cam.screen_offset = cdecl.offset;
            opts.camera_override = Some(cam);
        } else {
            return usage_err(&format!("unknown saved camera preset '{cname}'"), json);
        }
    }

    if let Some(ref rp) = ref_path {
        match RgbaImage::load_png(rp) {
            Ok(img) => opts.reference = Some(img),
            Err(e) => {
                emit_error("E030", "reference_load_failed", &e, json);
                return 1;
            }
        }
    }

    let check_rep = if matches!(opts.mode, DisplayMode::Issues) {
        Some(run_check_with_tier(&asset, None, CheckConfig::default()))
    } else {
        None
    };

    let rendered = match render_asset(&asset, &opts, check_rep.as_ref()) {
        Ok(r) => r,
        Err(e) => {
            emit_error("E031", "render_error", &e, json);
            return 1;
        }
    };

    let out = out_path.unwrap_or_else(|| inp.with_extension("png"));
    if let Err(e) = rendered.image.save_png(&out) {
        emit_error("E032", "png_write_error", &e, json);
        return 1;
    }

    let sidecar_path = RenderSidecar::sidecar_path_for(&out);
    if let Err(e) = rendered.sidecar.save(&sidecar_path) {
        emit_error("E033", "sidecar_write_error", &e, json);
        return 1;
    }

    if let Some(ref idp) = id_buffer_path
        && let Err(e) = rendered.id_buffer_image.save_png(idp)
    {
        emit_error("E032", "id_buffer_write_error", &e, json);
        return 1;
    }

    if let Some(ref sname) = save_camera_name
        && let Some(first_view) = rendered.sidecar.views.first()
        && let Err(e) = save_named_camera(&inp, sname, &first_view.camera)
    {
        emit_error("E034", "camera_save_error", &e, json);
        return 1;
    }

    if json {
        let mut m = BTreeMap::new();
        m.insert("ok".to_string(), true.into());
        m.insert("image".to_string(), out.display().to_string().into());
        m.insert("sidecar".to_string(), sidecar_path.display().to_string().into());
        m.insert("width".to_string(), rendered.image.width.into());
        m.insert("height".to_string(), rendered.image.height.into());
        m.insert("geometry_hash".to_string(), asset.geometry_hash.into());
        let total_labels: usize = rendered
            .sidecar
            .views
            .iter()
            .map(|v| v.visible_aliases.len())
            .sum();
        m.insert("visible_labels".to_string(), total_labels.into());
        println!("{}", JsonValue::Object(m).to_string_pretty());
    } else {
        let total_labels: usize = rendered
            .sidecar
            .views
            .iter()
            .map(|v| v.visible_aliases.len())
            .sum();
        println!(
            "rendered {} ({}x{}, {} view(s), {} label(s), sidecar: {})",
            out.display(),
            rendered.image.width,
            rendered.image.height,
            rendered.sidecar.views.len(),
            total_labels,
            sidecar_path.display()
        );
    }
    0
}

// ============================================================================
// PICK
// ============================================================================

fn cmd_pick(args: &[String]) -> u8 {
    let mut input: Option<PathBuf> = None;
    let mut sidecar_path: Option<PathBuf> = None;
    let mut query: Option<PickQuery> = None;
    let mut ray_origin: Option<Vec3> = None;
    let mut ray_dir: Option<Vec3> = None;
    let mut mode: Option<PickMode> = None;
    let mut cell: Option<String> = None;
    let mut radius_px = 12.0;
    let mut only = Vec::new();
    let mut hide = Vec::new();
    let mut confirm_path = None;
    let mut json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--sidecar" => match next_arg(args, &mut i, "--sidecar") {
                Ok(v) => sidecar_path = Some(PathBuf::from(v)),
                Err(e) => return usage_err(&e, json),
            },
            "--label" => match next_arg(args, &mut i, "--label") {
                Ok(v) => query = Some(PickQuery::Label(v.to_string())),
                Err(e) => return usage_err(&e, json),
            },
            "--pixel" => match next_arg(args, &mut i, "--pixel")
                .and_then(|v| parse_csv_f64::<2>(v, "--pixel"))
            {
                Ok(p) => query = Some(PickQuery::Pixel(p[0], p[1])),
                Err(e) => return usage_err(&e, json),
            },
            "--rect" => match next_arg(args, &mut i, "--rect")
                .and_then(|v| parse_csv_f64::<4>(v, "--rect"))
            {
                Ok(r) => query = Some(PickQuery::Rect(r[0], r[1], r[2], r[3])),
                Err(e) => return usage_err(&e, json),
            },
            "--lasso" => match next_arg(args, &mut i, "--lasso") {
                Ok(v) => {
                    let mut pts = Vec::new();
                    for seg in v.split(';') {
                        if seg.trim().is_empty() {
                            continue;
                        }
                        match parse_csv_f64::<2>(seg, "--lasso") {
                            Ok(p) => pts.push(p),
                            Err(e) => return usage_err(&e, json),
                        }
                    }
                    query = Some(PickQuery::Lasso(pts));
                }
                Err(e) => return usage_err(&e, json),
            },
            "--origin" => match next_arg(args, &mut i, "--origin")
                .and_then(|v| parse_csv_f64::<3>(v, "--origin"))
            {
                Ok(a) => ray_origin = Some(Vec3::from_array(a)),
                Err(e) => return usage_err(&e, json),
            },
            "--dir" => match next_arg(args, &mut i, "--dir")
                .and_then(|v| parse_csv_f64::<3>(v, "--dir"))
            {
                Ok(a) => ray_dir = Some(Vec3::from_array(a)),
                Err(e) => return usage_err(&e, json),
            },
            "--mode" => match next_arg(args, &mut i, "--mode").and_then(PickMode::parse) {
                Ok(m) => mode = Some(m),
                Err(e) => return usage_err(&e, json),
            },
            "--cell" => match next_arg(args, &mut i, "--cell") {
                Ok(v) => cell = Some(v.to_string()),
                Err(e) => return usage_err(&e, json),
            },
            "--radius" => match next_arg(args, &mut i, "--radius")
                .and_then(|v| v.parse::<f64>().map_err(|e| e.to_string()))
            {
                Ok(v) => radius_px = v.max(0.0),
                Err(e) => return usage_err(&e, json),
            },
            "--only" => match next_arg(args, &mut i, "--only") {
                Ok(v) => only = parse_csv_strings(v),
                Err(e) => return usage_err(&e, json),
            },
            "--hide" => match next_arg(args, &mut i, "--hide") {
                Ok(v) => hide = parse_csv_strings(v),
                Err(e) => return usage_err(&e, json),
            },
            "--confirm" => match next_arg(args, &mut i, "--confirm") {
                Ok(v) => confirm_path = Some(PathBuf::from(v)),
                Err(e) => return usage_err(&e, json),
            },
            "--json" => json = true,
            s if s.starts_with('-') => {
                return usage_err(&format!("unknown flag '{s}' for pick"), json);
            }
            pos => input = Some(PathBuf::from(pos)),
        }
        i += 1;
    }

    if query.is_none()
        && let (Some(origin), Some(dir)) = (ray_origin, ray_dir)
    {
        query = Some(PickQuery::Ray { origin, dir });
    }

    let (Some(inp), Some(q)) = (input, query) else {
        return usage_err(
            "usage: blunder pick <file.blu> --sidecar <meta.json> (--label f3.e1 | --pixel x,y | --rect ... | --origin x,y,z --dir dx,dy,dz) [--mode face|edge|vertex|loop|ring|through] [--confirm out.png]",
            json,
        );
    };

    let asset = match load_and_eval(&inp, None) {
        Ok(a) => a,
        Err(e) => return handle_load_error(e, json),
    };

    let sidecar = if let Some(ref sp) = sidecar_path {
        match RenderSidecar::load(sp) {
            Ok(sc) => Some(sc),
            Err(e) => {
                emit_error("E040", "sidecar_load_error", &e, json);
                return 2;
            }
        }
    } else {
        None
    };

    let opts = PickOptions {
        query: q,
        mode,
        cell,
        radius_px,
        only,
        hide,
        confirm_path,
    };

    match run_pick(&asset, sidecar.as_ref(), &opts) {
        Ok(res) => {
            if json {
                println!("{}", res.to_json().to_string_pretty());
            } else {
                print!("{}", res.format_text());
            }
            0
        }
        Err(msg) => {
            emit_error("E041", "pick_failed", &msg, json);
            1
        }
    }
}

// ============================================================================
// INFO
// ============================================================================

fn cmd_info(args: &[String]) -> u8 {
    let mut input: Option<PathBuf> = None;
    let mut tier_override = None;
    let mut json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--fidelity" => match next_arg(args, &mut i, "--fidelity")
                .and_then(FidelityTier::parse)
            {
                Ok(t) => tier_override = Some(t),
                Err(e) => return usage_err(&e, json),
            },
            "--json" => json = true,
            s if s.starts_with('-') => {
                return usage_err(&format!("unknown flag '{s}' for info"), json);
            }
            pos => input = Some(PathBuf::from(pos)),
        }
        i += 1;
    }

    let Some(inp) = input else {
        return usage_err("usage: blunder info <file.blu> [--fidelity tier] [--json]", json);
    };

    let asset = match load_and_eval(&inp, None) {
        Ok(a) => a,
        Err(e) => return handle_load_error(e, json),
    };

    let info = compute_asset_info(&asset, tier_override);
    if json {
        println!("{}", info.to_json().to_string_pretty());
    } else {
        print!("{}", info.format_text());
    }
    0
}

// ============================================================================
// EXPAND
// ============================================================================

fn cmd_expand(args: &[String]) -> u8 {
    let mut input: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut until_op: Option<String> = None;
    let mut json = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => match next_arg(args, &mut i, "-o") {
                Ok(v) => out_path = Some(PathBuf::from(v)),
                Err(e) => return usage_err(&e, json),
            },
            "--until" => match next_arg(args, &mut i, "--until") {
                Ok(v) => until_op = Some(v.to_string()),
                Err(e) => return usage_err(&e, json),
            },
            "--json" => json = true,
            s if s.starts_with('-') => {
                return usage_err(&format!("unknown flag '{s}' for expand"), json);
            }
            pos => input = Some(PathBuf::from(pos)),
        }
        i += 1;
    }

    let Some(inp) = input else {
        return usage_err(
            "usage: blunder expand <file.blu> [--until <op_id>] [-o out.blu] [--json]",
            json,
        );
    };

    let asset = match load_and_eval(&inp, until_op.as_deref()) {
        Ok(a) => a,
        Err(e) => return handle_load_error(e, json),
    };

    let text = format_expanded_blu(&asset);
    if let Some(ref op) = out_path {
        if let Err(e) = write_text_file(op, &text) {
            emit_error("E000", "io_error", &e, json);
            return 1;
        }
        if json {
            let mut m = BTreeMap::new();
            m.insert("ok".to_string(), true.into());
            m.insert("output".to_string(), op.display().to_string().into());
            println!("{}", JsonValue::Object(m).to_string_pretty());
        } else {
            println!("expanded to {}", op.display());
        }
    } else if json {
        let mut m = BTreeMap::new();
        m.insert("ok".to_string(), true.into());
        m.insert("source".to_string(), text.into());
        println!("{}", JsonValue::Object(m).to_string_pretty());
    } else {
        print!("{text}");
    }
    0
}

fn write_text_file(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, text).map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

fn usage_err(msg: &str, json: bool) -> u8 {
    emit_error("U001", "usage", msg, json);
    2
}
