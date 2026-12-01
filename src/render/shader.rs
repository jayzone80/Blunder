//! Shading models, display modes, greedy face graph-coloring, matcap, and heatmaps.

use std::collections::{BTreeMap, BTreeSet};

use crate::math::Vec3;
use crate::mesh::PolyMesh;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    Shaded,
    Wireframe,
    ShadedWireframe,
    Silhouette,
    Matcap,
    Normals,
    Orientation,
    Submesh,
    FaceColors,
    Cage,
    CageEval,
    Falloff,
    Issues,
}

impl DisplayMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "shaded" => Ok(Self::Shaded),
            "wireframe" | "wire" => Ok(Self::Wireframe),
            "shaded+wireframe" | "shaded_wireframe" | "shaded-wireframe" => {
                Ok(Self::ShadedWireframe)
            }
            "silhouette" | "sil" => Ok(Self::Silhouette),
            "matcap" | "studio" => Ok(Self::Matcap),
            "normals" | "normal" => Ok(Self::Normals),
            "orientation" | "backface" => Ok(Self::Orientation),
            "submesh" | "submeshes" => Ok(Self::Submesh),
            "face_colors" | "face-colors" | "faces" => Ok(Self::FaceColors),
            "cage" => Ok(Self::Cage),
            "cage+eval" | "cage_eval" | "cage-eval" => Ok(Self::CageEval),
            "falloff" | "heatmap" => Ok(Self::Falloff),
            "issues" | "check" => Ok(Self::Issues),
            other => Err(format!(
                "unknown display mode '{other}' (valid: shaded, wireframe, shaded+wireframe, silhouette, matcap, normals, orientation, submesh, face_colors, cage, cage+eval, falloff, issues)"
            )),
        }
    }
}

/// High-contrast 8-color palette for adjacent-face coloring and submesh coloring.
pub const CONTRAST_PALETTE: [[f64; 3]; 8] = [
    [0.90, 0.30, 0.28], // coral red
    [0.24, 0.62, 0.88], // sky blue
    [0.32, 0.78, 0.42], // emerald
    [0.95, 0.76, 0.22], // amber gold
    [0.68, 0.40, 0.86], // violet
    [0.20, 0.76, 0.76], // teal
    [0.94, 0.52, 0.22], // orange
    [0.86, 0.42, 0.68], // magenta
];

/// Greedy graph coloring over face adjacency so neighboring faces always receive contrasting colors.
pub fn compute_face_color_indices(mesh: &PolyMesh) -> Vec<usize> {
    let adj = mesh.edge_adjacency();
    let mut nbrs: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); mesh.faces.len()];
    for inc in adj.values() {
        for i in 0..inc.len() {
            for j in (i + 1)..inc.len() {
                let f0 = inc[i].0;
                let f1 = inc[j].0;
                if f0 != f1 {
                    nbrs[f0].insert(f1);
                    nbrs[f1].insert(f0);
                }
            }
        }
    }
    let mut colors = vec![usize::MAX; mesh.faces.len()];
    for fi in 0..mesh.faces.len() {
        let mut used = [false; 8];
        for &nf in &nbrs[fi] {
            if colors[nf] < 8 {
                used[colors[nf]] = true;
            }
        }
        let chosen = (0..8)
            .find(|&c| !used[c])
            .unwrap_or(fi % CONTRAST_PALETTE.len());
        colors[fi] = chosen;
    }
    colors
}

/// 3-point studio lighting + hemisphere ambient with PBR metallic/roughness response.
pub fn shade_studio(
    world_n: Vec3,
    view_dir: Vec3,
    base_color: [f64; 3],
    metallic: f64,
    roughness: f64,
) -> [u8; 4] {
    let n = world_n.try_normalized().unwrap_or(Vec3::Y);
    let v = view_dir.try_normalized().unwrap_or(Vec3::Z);

    let key_dir = Vec3::new(0.55, 0.75, 0.65).normalized();
    let fill_dir = Vec3::new(-0.70, 0.30, 0.45).normalized();
    let rim_dir = Vec3::new(-0.20, 0.60, -0.80).normalized();

    let key_ndotl = n.dot(key_dir).max(0.0);
    let fill_ndotl = n.dot(fill_dir).max(0.0);
    let rim_ndotl = n.dot(rim_dir).max(0.0);

    // Hemisphere sky/ground ambient
    let hemi = (n.y * 0.5 + 0.5).clamp(0.0, 1.0);
    let amb = [
        0.16 + 0.14 * hemi,
        0.17 + 0.15 * hemi,
        0.19 + 0.17 * hemi,
    ];

    // Specular (Blinn-Phong shaped by roughness)
    let r = roughness.clamp(0.05, 1.0);
    let shininess = 2.0 / (r * r) - 1.0;
    let spec_strength = (1.0 - r * 0.7) * (0.25 + 0.75 * metallic);

    let h_key = (key_dir + v).normalized();
    let spec_key = n.dot(h_key).max(0.0).powf(shininess.min(256.0)) * spec_strength;
    let h_rim = (rim_dir + v).normalized();
    let spec_rim = n.dot(h_rim).max(0.0).powf((shininess * 0.5).min(128.0)) * spec_strength * 0.55;

    let diff_scale = 1.0 - metallic * 0.55;
    let mut rgb = [0.0f64; 3];
    for c in 0..3 {
        let albedo = base_color[c];
        let diff = albedo * diff_scale * (amb[c] + key_ndotl * 0.85 + fill_ndotl * 0.32 + rim_ndotl * 0.20);
        let spec_tint = albedo * metallic + (1.0 - metallic);
        let spec = spec_tint * (spec_key * 0.9 + spec_rim * 0.5);
        rgb[c] = diff + spec;
    }
    to_srgb_rgba(rgb)
}

/// Procedural glossy studio reflective matcap (exposes shading ripples & normal errors starkly).
pub fn shade_matcap(view_n: Vec3) -> [u8; 4] {
    let n = view_n.try_normalized().unwrap_or(Vec3::Z);
    // Studio softbox dome bands + sharp horizon reflection + glossy top highlight
    let horizon = (-((n.y * 5.5).powi(2))).exp();
    let top_box = ((-((n.x - 0.25) * 3.5).powi(2) - ((n.y - 0.55) * 3.5).powi(2)).exp()) * 0.95;
    let left_strip = ((-((n.x + 0.62) * 5.0).powi(2) - (n.y * 1.4).powi(2)).exp()) * 0.55;
    let fresnel = (1.0 - n.z.max(0.0)).powf(2.4);

    let base_r = 0.20 + 0.16 * (n.y * 0.5 + 0.5) + 0.25 * horizon + 0.65 * top_box + 0.20 * left_strip + 0.18 * fresnel;
    let base_g = 0.21 + 0.17 * (n.y * 0.5 + 0.5) + 0.26 * horizon + 0.66 * top_box + 0.24 * left_strip + 0.20 * fresnel;
    let base_b = 0.25 + 0.18 * (n.y * 0.5 + 0.5) + 0.28 * horizon + 0.68 * top_box + 0.30 * left_strip + 0.26 * fresnel;
    to_srgb_rgba([base_r, base_g, base_b])
}

/// World-space normal visualization (XYZ mapped to RGB).
pub fn shade_normal_rgb(world_n: Vec3) -> [u8; 4] {
    let n = world_n.try_normalized().unwrap_or(Vec3::Y);
    [
        ((n.x * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
        ((n.y * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
        ((n.z * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
        255,
    ]
}

/// Falloff heatmap: 0.0 -> slate blue, 0.25 -> cyan, 0.5 -> green, 0.75 -> yellow, 1.0 -> bright red.
pub fn shade_falloff(w: f64, ndotl: f64) -> [u8; 4] {
    let w = w.clamp(0.0, 1.0);
    let col = if w <= 1e-6 {
        [0.24, 0.27, 0.34]
    } else if w < 0.33 {
        let t = w / 0.33;
        [0.12 * (1.0 - t) + 0.10 * t, 0.38 * (1.0 - t) + 0.85 * t, 0.88 * (1.0 - t) + 0.82 * t]
    } else if w < 0.66 {
        let t = (w - 0.33) / 0.33;
        [0.10 * (1.0 - t) + 0.95 * t, 0.85 * (1.0 - t) + 0.88 * t, 0.82 * (1.0 - t) + 0.12 * t]
    } else {
        let t = (w - 0.66) / 0.34;
        [0.95, 0.88 * (1.0 - t) + 0.14 * t, 0.12 * (1.0 - t) + 0.10 * t]
    };
    let lit = 0.45 + 0.55 * ndotl.max(0.0);
    to_srgb_rgba([col[0] * lit, col[1] * lit, col[2] * lit])
}

pub fn to_srgb_rgba(rgb: [f64; 3]) -> [u8; 4] {
    let conv = |c: f64| -> u8 {
        let c = c.clamp(0.0, 1.0);
        let s = c.powf(1.0 / 2.2);
        (s * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [conv(rgb[0]), conv(rgb[1]), conv(rgb[2]), 255]
}

/// Encode 1-based face table index into exact 24-bit RGB (0 = background `[0,0,0,255]`).
#[inline]
pub fn encode_id_rgb(id: u32) -> [u8; 4] {
    [
        ((id >> 16) & 0xFF) as u8,
        ((id >> 8) & 0xFF) as u8,
        (id & 0xFF) as u8,
        255,
    ]
}

/// Decode 24-bit RGB back into 1-based face table index (`0` = background).
#[inline]
pub fn decode_id_rgb(rgba: [u8; 4]) -> u32 {
    ((rgba[0] as u32) << 16) | ((rgba[1] as u32) << 8) | (rgba[2] as u32)
}

/// Build lookup of submesh -> face issue severity (`2` = error, `1` = warning) from `CheckReport`.
pub fn build_issue_map(
    report: &crate::check::CheckReport,
) -> BTreeMap<String, BTreeMap<String, u8>> {
    let mut out: BTreeMap<String, BTreeMap<String, u8>> = BTreeMap::new();
    for d in &report.diagnostics {
        let lvl = match d.severity {
            crate::check::Severity::Error => 2u8,
            crate::check::Severity::Warning => 1u8,
        };
        let entry = out.entry(d.submesh.clone()).or_default();
        for el in &d.elements {
            entry
                .entry(el.clone())
                .and_modify(|v| *v = (*v).max(lvl))
                .or_insert(lvl);
        }
    }
    out
}
