//! `info` command: complete topological, geometric, shading, and tier-budget statistics (§5.5).

use std::collections::BTreeMap;

use crate::check::FidelityTier;
use crate::check::validate::{signed_volume, trace_boundary_loops};
use crate::dsl::TopologyIntent;
use crate::export::json::JsonValue;
use crate::math::Aabb;
use crate::mesh::PolyMesh;
use crate::ops::EvaluatedAsset;

#[derive(Debug, Clone)]
pub struct MeshStats {
    pub verts: usize,
    pub faces: usize,
    pub tris: usize,
    pub quads: usize,
    pub triangulated_tris: usize,
    pub aabb: Aabb,
    pub surface_area: f64,
    pub volume: Option<f64>,
    pub boundary_loops: usize,
    pub genus: Option<i64>,
    pub quad_ratio: f64,
    pub poles: usize,
    pub edge_len_min: f64,
    pub edge_len_mean: f64,
    pub edge_len_max: f64,
    pub hard_edges: usize,
    pub creased_edges: usize,
}

impl MeshStats {
    pub fn compute(mesh: &PolyMesh) -> Self {
        let mut tris = 0usize;
        let mut quads = 0usize;
        let mut area = 0.0;
        for (fi, f) in mesh.faces.iter().enumerate() {
            if f.verts.len() == 3 {
                tris += 1;
            } else {
                quads += 1;
            }
            area += mesh.face_area(fi);
        }
        let triangulated_tris = tris + quads * 2;
        let faces = mesh.faces.len();
        let quad_ratio = if faces > 0 {
            (quads as f64) / (faces as f64)
        } else {
            0.0
        };

        let adj = mesh.edge_adjacency();
        let boundary_edges: std::collections::BTreeSet<_> = adj
            .iter()
            .filter(|(_, inc)| inc.len() == 1)
            .map(|(k, _)| k.clone())
            .collect();
        let boundary_loops = trace_boundary_loops(mesh, &boundary_edges).len();

        let volume = if matches!(mesh.topology, TopologyIntent::Closed) && boundary_edges.is_empty()
        {
            Some(signed_volume(mesh))
        } else {
            None
        };

        // Euler characteristic chi = V - E + F = 2 - 2g - b -> g = (2 - b - chi) / 2 (for 1 connected component)
        let v_used = mesh
            .vert_to_faces()
            .iter()
            .filter(|fs| !fs.is_empty())
            .count() as i64;
        let e_cnt = adj.len() as i64;
        let f_cnt = faces as i64;
        let chi = v_used - e_cnt + f_cnt;
        let b = boundary_loops as i64;
        let genus = if v_used > 0 && (2 - b - chi) % 2 == 0 {
            Some(((2 - b - chi) / 2).max(0))
        } else {
            None
        };

        let vn = mesh.vert_neighbors();
        let poles = vn
            .iter()
            .filter(|ns| !ns.is_empty() && ns.len() != 4)
            .count();

        let mut e_min = f64::INFINITY;
        let mut e_max = 0.0f64;
        let mut e_sum = 0.0f64;
        let mut hard_edges = 0usize;
        for ek in adj.keys() {
            let a = mesh.verts[mesh.vert_index[&ek.a]].pos;
            let b = mesh.verts[mesh.vert_index[&ek.b]].pos;
            let l = a.dist(b);
            e_min = e_min.min(l);
            e_max = e_max.max(l);
            e_sum += l;
            if mesh.is_edge_hard(ek, &adj) {
                hard_edges += 1;
            }
        }
        let edge_len_min = if e_min.is_finite() { e_min } else { 0.0 };
        let edge_len_mean = if !adj.is_empty() {
            e_sum / (adj.len() as f64)
        } else {
            0.0
        };
        let creased_edges = mesh.edge_creases.values().filter(|&&w| w > 0.0).count();

        Self {
            verts: mesh.verts.len(),
            faces,
            tris,
            quads,
            triangulated_tris,
            aabb: mesh.aabb(),
            surface_area: area,
            volume,
            boundary_loops,
            genus,
            quad_ratio,
            poles,
            edge_len_min,
            edge_len_mean,
            edge_len_max: e_max,
            hard_edges,
            creased_edges,
        }
    }

    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("verts".to_string(), self.verts.into());
        m.insert("faces".to_string(), self.faces.into());
        m.insert("tris".to_string(), self.tris.into());
        m.insert("quads".to_string(), self.quads.into());
        m.insert("triangulated_tris".to_string(), self.triangulated_tris.into());
        let mut bm = BTreeMap::new();
        bm.insert(
            "min".to_string(),
            JsonValue::Array(self.aabb.min.to_array().into_iter().map(Into::into).collect()),
        );
        bm.insert(
            "max".to_string(),
            JsonValue::Array(self.aabb.max.to_array().into_iter().map(Into::into).collect()),
        );
        bm.insert(
            "size".to_string(),
            JsonValue::Array(self.aabb.size().to_array().into_iter().map(Into::into).collect()),
        );
        bm.insert(
            "center".to_string(),
            JsonValue::Array(self.aabb.center().to_array().into_iter().map(Into::into).collect()),
        );
        m.insert("bounds".to_string(), bm.into());
        m.insert("surface_area".to_string(), self.surface_area.into());
        if let Some(v) = self.volume {
            m.insert("volume".to_string(), v.into());
        }
        m.insert("boundary_loops".to_string(), self.boundary_loops.into());
        if let Some(g) = self.genus {
            m.insert("genus".to_string(), g.into());
        }
        m.insert("quad_ratio".to_string(), self.quad_ratio.into());
        m.insert("poles".to_string(), self.poles.into());
        let mut em = BTreeMap::new();
        em.insert("min".to_string(), self.edge_len_min.into());
        em.insert("mean".to_string(), self.edge_len_mean.into());
        em.insert("max".to_string(), self.edge_len_max.into());
        m.insert("edge_length".to_string(), em.into());
        m.insert("hard_edges".to_string(), self.hard_edges.into());
        m.insert("creased_edges".to_string(), self.creased_edges.into());
        m.into()
    }
}

pub struct AssetInfo {
    pub asset_name: String,
    pub geometry_hash: String,
    pub submeshes: Vec<(String, MeshStats, MeshStats)>, // (name, cage, evaluated)
    pub instance_count: usize,
    pub total_eval_tris: usize,
    pub total_bounds: Aabb,
    pub tier_status: Option<TierBudgetStatus>,
}

pub struct TierBudgetStatus {
    pub tier: FidelityTier,
    pub min_tris: usize,
    pub max_tris: Option<usize>,
    pub verdict: String, // "ok" | "under_budget" | "over_budget"
    pub note: String,
}

pub fn compute_asset_info(asset: &EvaluatedAsset, tier_override: Option<FidelityTier>) -> AssetInfo {
    let mut subs = Vec::new();
    let mut total_tris = 0usize;
    let mut total_bounds = Aabb::EMPTY;

    let instanced_submeshes: std::collections::BTreeSet<&str> = asset
        .instances
        .iter()
        .map(|i| i.submesh.as_str())
        .collect();

    let mut sub_tri_map: BTreeMap<String, usize> = BTreeMap::new();
    for s in &asset.submeshes {
        let cage_st = MeshStats::compute(&s.cage);
        let eval_st = MeshStats::compute(&s.evaluated);
        if !instanced_submeshes.contains(s.name.as_str()) {
            total_tris += eval_st.triangulated_tris;
            total_bounds = total_bounds.union(&eval_st.aabb);
        }
        sub_tri_map.insert(s.name.clone(), eval_st.triangulated_tris);
        subs.push((s.name.clone(), cage_st, eval_st));
    }
    for inst in &asset.instances {
        if let Some(&t) = sub_tri_map.get(&inst.submesh) {
            total_tris += t;
        }
        if let Some(sub) = asset.submesh(&inst.submesh) {
            for v in &sub.evaluated.verts {
                total_bounds.include(inst.matrix.mul_point(v.pos));
            }
        }
    }

    let tier = tier_override.or_else(|| {
        asset
            .tier
            .as_deref()
            .and_then(|t| FidelityTier::parse(t).ok())
    });

    let tier_status = tier.map(|t| {
        let (min_t, max_t) = t.budget(asset.category);
        let (verdict, note) = if total_tris < min_t {
            (
                "under_budget".to_string(),
                format!(
                    "WARNING: {total_tris} tris is under `{}` minimum ({min_t} tris) — check for missing secondary/tertiary detail or bevels",
                    t.spec().name
                ),
            )
        } else if let Some(max) = max_t
            && total_tris > max
        {
            (
                "over_budget".to_string(),
                format!(
                    "WARNING: {total_tris} tris exceeds `{}` maximum ({max} tris)",
                    t.spec().name
                ),
            )
        } else {
            (
                "ok".to_string(),
                format!("within `{}` triangle budget", t.spec().name),
            )
        };
        TierBudgetStatus {
            tier: t,
            min_tris: min_t,
            max_tris: max_t,
            verdict,
            note,
        }
    });

    AssetInfo {
        asset_name: asset.name.clone(),
        geometry_hash: asset.geometry_hash.clone(),
        submeshes: subs,
        instance_count: asset.instances.len(),
        total_eval_tris: total_tris,
        total_bounds,
        tier_status,
    }
}

impl AssetInfo {
    pub fn format_text(&self) -> String {
        let mut out = format!(
            "asset: {} (hash: {})\n",
            self.asset_name,
            &self.geometry_hash[..12]
        );
        let sz = self.total_bounds.size();
        out.push_str(&format!(
            "total evaluated tris (incl. {} instance(s)): {} | bounds: {:.3} x {:.3} x {:.3} m\n",
            self.instance_count, self.total_eval_tris, sz.x, sz.y, sz.z
        ));
        if let Some(ref ts) = self.tier_status {
            let max_s = ts
                .max_tris
                .map(|m| m.to_string())
                .unwrap_or_else(|| "inf".to_string());
            out.push_str(&format!(
                "fidelity [{}] budget {}..{}: {} ({})\n",
                ts.tier.spec().name, ts.min_tris, max_s, ts.verdict, ts.note
            ));
        }
        for (name, cage, eval) in &self.submeshes {
            out.push_str(&format!("\nsubmesh `{name}`:\n"));
            out.push_str(&format!(
                "  cage:      {} verts, {} faces ({} quads, {} tris -> {} triangulated tris), quad_ratio={:.1}%\n",
                cage.verts,
                cage.faces,
                cage.quads,
                cage.tris,
                cage.triangulated_tris,
                cage.quad_ratio * 100.0
            ));
            out.push_str(&format!(
                "  evaluated: {} verts, {} faces ({} quads, {} tris -> {} triangulated tris), quad_ratio={:.1}%\n",
                eval.verts,
                eval.faces,
                eval.quads,
                eval.tris,
                eval.triangulated_tris,
                eval.quad_ratio * 100.0
            ));
            let s = eval.aabb.size();
            let c = eval.aabb.center();
            out.push_str(&format!(
                "  bounds:    size=[{:.3}, {:.3}, {:.3}]m center=[{:.3}, {:.3}, {:.3}]m area={:.4}m²",
                s.x, s.y, s.z, c.x, c.y, c.z, eval.surface_area
            ));
            if let Some(v) = eval.volume {
                out.push_str(&format!(" volume={v:.5}m³"));
            }
            out.push('\n');
            out.push_str(&format!(
                "  topology:  boundary_loops={} genus={} poles={} edge_len=[{:.4}, {:.4}, {:.4}]m hard={} creases={}\n",
                eval.boundary_loops,
                eval.genus
                    .map(|g| g.to_string())
                    .unwrap_or_else(|| "n/a".to_string()),
                eval.poles,
                eval.edge_len_min,
                eval.edge_len_mean,
                eval.edge_len_max,
                eval.hard_edges,
                eval.creased_edges
            ));
        }
        out
    }

    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("asset".to_string(), self.asset_name.clone().into());
        m.insert("geometry_hash".to_string(), self.geometry_hash.clone().into());
        m.insert("instances".to_string(), self.instance_count.into());
        m.insert("total_evaluated_tris".to_string(), self.total_eval_tris.into());
        if let Some(ref ts) = self.tier_status {
            let mut tm = BTreeMap::new();
            tm.insert("tier".to_string(), ts.tier.spec().name.into());
            tm.insert("min_tris".to_string(), ts.min_tris.into());
            if let Some(max) = ts.max_tris {
                tm.insert("max_tris".to_string(), max.into());
            }
            tm.insert("verdict".to_string(), ts.verdict.clone().into());
            tm.insert("note".to_string(), ts.note.clone().into());
            m.insert("fidelity".to_string(), tm.into());
        }
        let mut smap = BTreeMap::new();
        for (name, cage, eval) in &self.submeshes {
            let mut entry = BTreeMap::new();
            entry.insert("cage".to_string(), cage.to_json());
            entry.insert("evaluated".to_string(), eval.to_json());
            smap.insert(name.clone(), entry.into());
        }
        m.insert("submeshes".to_string(), smap.into());
        m.into()
    }
}
