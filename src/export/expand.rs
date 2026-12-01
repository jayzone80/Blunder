//! `expand` exporter: emits evaluated geometry as clean, explicit `.blu` source.

use std::fmt::Write;

use crate::dsl::{AssetCategory, FaceStrength, NormalMode, NormalWeight, TopologyIntent};
use crate::math::canon_f64;
use crate::ops::EvaluatedAsset;

pub fn format_expanded_blu(asset: &EvaluatedAsset) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Expanded by blunder (geometry_hash: {})", asset.geometry_hash);
    let _ = writeln!(out, "asset \"{}\" {{", asset.name);
    if let Some(ref t) = asset.tier {
        let _ = writeln!(out, "  tier {t}");
    }
    let cat = match asset.category {
        AssetCategory::Prop => "prop",
        AssetCategory::Hero => "hero",
    };
    let _ = writeln!(out, "  category {cat}");
    let _ = writeln!(out, "}}\n");

    for mat in asset.materials.values() {
        let _ = writeln!(out, "material {} {{", mat.name);
        let _ = writeln!(
            out,
            "  base_color [{:.4}, {:.4}, {:.4}]",
            mat.base_color[0], mat.base_color[1], mat.base_color[2]
        );
        let _ = writeln!(out, "  metallic {:.4}", mat.metallic);
        let _ = writeln!(out, "  roughness {:.4}", mat.roughness);
        let _ = writeln!(out, "}}\n");
    }

    for sub in &asset.submeshes {
        let m = &sub.evaluated;
        let _ = writeln!(out, "submesh {} {{", m.name);
        let topo = match m.topology {
            TopologyIntent::Closed => "closed",
            TopologyIntent::Open => "open",
        };
        let _ = writeln!(out, "  topology {topo}");
        if let Some(ref mat) = m.material {
            let _ = writeln!(out, "  material {mat}");
        }
        let _ = writeln!(out, "  shading {{");
        let nm = match m.shading.normals {
            NormalMode::Flat => "flat",
            NormalMode::Smooth => "smooth",
            NormalMode::Weighted => "weighted",
        };
        let nw = match m.shading.weight {
            NormalWeight::Area => "area",
            NormalWeight::Angle => "angle",
            NormalWeight::AreaAngle => "area_angle",
        };
        let _ = writeln!(out, "    normals {nm}");
        let _ = writeln!(out, "    weight {nw}");
        if let Some(as_deg) = m.shading.auto_smooth_deg {
            let _ = writeln!(out, "    auto_smooth {:.2}deg", as_deg);
        }
        let _ = writeln!(out, "  }}\n");

        // Sanitize dotted IDs into valid single-token vertex/face ids for expanded `.blu`
        let sanitize = |s: &str| s.replace('.', "_");

        for v in &m.verts {
            let _ = writeln!(
                out,
                "  v {} {:.6} {:.6} {:.6}",
                sanitize(&v.id),
                canon_f64(v.pos.x),
                canon_f64(v.pos.y),
                canon_f64(v.pos.z)
            );
        }
        out.push('\n');
        for f in &m.faces {
            let _ = write!(out, "  f {}", sanitize(&f.id));
            for &vi in &f.verts {
                let _ = write!(out, " {}", sanitize(&m.verts[vi].id));
            }
            out.push('\n');
        }

        if !m.hard_edges.is_empty() {
            out.push('\n');
            for ek in &m.hard_edges {
                let _ = writeln!(
                    out,
                    "  hard_edge edge({}, {})",
                    sanitize(&ek.a),
                    sanitize(&ek.b)
                );
            }
        }
        if !m.edge_creases.is_empty() {
            out.push('\n');
            for (ek, &w) in &m.edge_creases {
                let _ = writeln!(
                    out,
                    "  crease edge({}, {}) weight={:.4}",
                    sanitize(&ek.a),
                    sanitize(&ek.b),
                    w
                );
            }
        }
        let strong_faces: Vec<String> = m
            .faces
            .iter()
            .filter(|f| f.strength == FaceStrength::Strong)
            .map(|f| sanitize(&f.id))
            .collect();
        let weak_faces: Vec<String> = m
            .faces
            .iter()
            .filter(|f| f.strength == FaceStrength::Weak)
            .map(|f| sanitize(&f.id))
            .collect();
        if !strong_faces.is_empty() {
            let _ = writeln!(out, "\n  face_strength strong faces([{}])", strong_faces.join(", "));
        }
        if !weak_faces.is_empty() {
            let _ = writeln!(out, "  face_strength weak faces([{}])", weak_faces.join(", "));
        }

        let _ = writeln!(out, "}}\n");
    }

    for inst in &asset.instances {
        let _ = writeln!(out, "instance {} of {} {{", inst.name, inst.submesh);
        let _ = writeln!(
            out,
            "  pos [{:.6}, {:.6}, {:.6}]",
            inst.pos.x, inst.pos.y, inst.pos.z
        );
        let _ = writeln!(
            out,
            "  rot [{:.4}deg, {:.4}deg, {:.4}deg]",
            inst.rot_rad.x.to_degrees(),
            inst.rot_rad.y.to_degrees(),
            inst.rot_rad.z.to_degrees()
        );
        let _ = writeln!(
            out,
            "  scale [{:.6}, {:.6}, {:.6}]",
            inst.scale.x, inst.scale.y, inst.scale.z
        );
        if let Some(ref mat) = inst.material {
            let _ = writeln!(out, "  material {mat}");
        }
        let _ = writeln!(out, "}}\n");
    }

    out
}
