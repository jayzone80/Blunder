//! Pure-Rust deterministic glTF 2.0 exporter (`.glb` and `.gltf` + `.bin`).

use std::collections::BTreeMap;
use std::path::Path;

use crate::export::json::JsonValue;
use crate::math::{Quat, canon_f32};
use crate::mesh::normals::build_render_mesh;
use crate::ops::EvaluatedAsset;

pub struct GltfOutput {
    pub json: String,
    pub bin: Vec<u8>,
}

/// Build deterministic glTF 2.0 JSON + single 4-byte-aligned binary buffer.
pub fn build_gltf(asset: &EvaluatedAsset, bin_uri: Option<&str>) -> Result<GltfOutput, String> {
    let mut bin: Vec<u8> = Vec::new();
    let mut buffer_views: Vec<JsonValue> = Vec::new();
    let mut accessors: Vec<JsonValue> = Vec::new();
    let mut meshes_json: Vec<JsonValue> = Vec::new();
    let mut nodes_json: Vec<JsonValue> = Vec::new();
    let mut scene_nodes: Vec<JsonValue> = Vec::new();

    // Deterministic material table
    let mut materials_json: Vec<JsonValue> = Vec::new();
    let mut mat_index: BTreeMap<String, usize> = BTreeMap::new();
    for (name, mat) in &asset.materials {
        let idx = materials_json.len();
        mat_index.insert(name.clone(), idx);
        let mut pbr = BTreeMap::new();
        pbr.insert(
            "baseColorFactor".to_string(),
            JsonValue::Array(vec![
                mat.base_color[0].clamp(0.0, 1.0).into(),
                mat.base_color[1].clamp(0.0, 1.0).into(),
                mat.base_color[2].clamp(0.0, 1.0).into(),
                1.0f64.into(),
            ]),
        );
        pbr.insert("metallicFactor".to_string(), mat.metallic.clamp(0.0, 1.0).into());
        pbr.insert("roughnessFactor".to_string(), mat.roughness.clamp(0.0, 1.0).into());

        let mut mj = BTreeMap::new();
        mj.insert("name".to_string(), name.clone().into());
        mj.insert("pbrMetallicRoughness".to_string(), pbr.into());
        materials_json.push(mj.into());
    }

    // Submeshes referenced by `instance` blocks act as shared mesh templates (no extra node at origin).
    let instanced_submeshes: std::collections::BTreeSet<&str> = asset
        .instances
        .iter()
        .map(|i| i.submesh.as_str())
        .collect();

    // Export each submesh as its own glTF mesh (and scene node if not purely instanced)
    let mut submesh_to_gltf_mesh: BTreeMap<String, usize> = BTreeMap::new();
    for sub in &asset.submeshes {
        let rmesh = build_render_mesh(&sub.evaluated);
        if rmesh.triangles.is_empty() || rmesh.positions.is_empty() {
            continue;
        }

        // Write POSITION (VEC3 f32) with exact f32 min/max
        pad4(&mut bin);
        let pos_offset = bin.len();
        let mut min_p = [f32::INFINITY; 3];
        let mut max_p = [f32::NEG_INFINITY; 3];
        for p in &rmesh.positions {
            let arr = p.to_f32_array();
            for i in 0..3 {
                min_p[i] = min_p[i].min(arr[i]);
                max_p[i] = max_p[i].max(arr[i]);
                bin.extend_from_slice(&arr[i].to_le_bytes());
            }
        }
        let pos_len = bin.len() - pos_offset;
        let pos_bv = push_buffer_view(&mut buffer_views, pos_offset, pos_len, 34962);
        let pos_acc = push_vec3_accessor(
            &mut accessors,
            pos_bv,
            rmesh.positions.len(),
            Some((min_p, max_p)),
        );

        // Write NORMAL (VEC3 f32, strictly normalized in f32 for glTF Validator compliance)
        pad4(&mut bin);
        let nrm_offset = bin.len();
        for n in &rmesh.normals {
            let mut nx = n.x as f32;
            let mut ny = n.y as f32;
            let mut nz = n.z as f32;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            if len > 1e-7 {
                nx /= len;
                ny /= len;
                nz /= len;
            } else {
                nx = 0.0;
                ny = 1.0;
                nz = 0.0;
            }
            bin.extend_from_slice(&canon_f32(nx).to_le_bytes());
            bin.extend_from_slice(&canon_f32(ny).to_le_bytes());
            bin.extend_from_slice(&canon_f32(nz).to_le_bytes());
        }
        let nrm_len = bin.len() - nrm_offset;
        let nrm_bv = push_buffer_view(&mut buffer_views, nrm_offset, nrm_len, 34962);
        let nrm_acc = push_vec3_accessor(&mut accessors, nrm_bv, rmesh.normals.len(), None);

        // Write INDICES (UNSIGNED_SHORT if < 65535 vertices to avoid 0xFFFF restart index, else UNSIGNED_INT)
        pad4(&mut bin);
        let idx_offset = bin.len();
        let use_u16 = rmesh.positions.len() < 65535;
        let idx_count = rmesh.triangles.len() * 3;
        if use_u16 {
            for tri in &rmesh.triangles {
                for &i in tri {
                    bin.extend_from_slice(&(i as u16).to_le_bytes());
                }
            }
        } else {
            for tri in &rmesh.triangles {
                for &i in tri {
                    bin.extend_from_slice(&i.to_le_bytes());
                }
            }
        }
        let idx_len = bin.len() - idx_offset;
        let idx_bv = push_buffer_view(&mut buffer_views, idx_offset, idx_len, 34963);
        let idx_acc = push_scalar_accessor(
            &mut accessors,
            idx_bv,
            idx_count,
            if use_u16 { 5123 } else { 5125 },
        );

        let mut attrs = BTreeMap::new();
        attrs.insert("POSITION".to_string(), pos_acc.into());
        attrs.insert("NORMAL".to_string(), nrm_acc.into());

        let mut prim = BTreeMap::new();
        prim.insert("attributes".to_string(), attrs.into());
        prim.insert("indices".to_string(), idx_acc.into());
        prim.insert("mode".to_string(), 4usize.into()); // TRIANGLES
        if let Some(ref mname) = sub.evaluated.material
            && let Some(&midx) = mat_index.get(mname)
        {
            prim.insert("material".to_string(), midx.into());
        }

        let gltf_mesh_idx = meshes_json.len();
        let mut mj = BTreeMap::new();
        mj.insert("name".to_string(), sub.name.clone().into());
        mj.insert("primitives".to_string(), JsonValue::Array(vec![prim.into()]));
        meshes_json.push(mj.into());
        submesh_to_gltf_mesh.insert(sub.name.clone(), gltf_mesh_idx);

        if !instanced_submeshes.contains(sub.name.as_str()) {
            let node_idx = nodes_json.len();
            let mut nj = BTreeMap::new();
            nj.insert("name".to_string(), sub.name.clone().into());
            nj.insert("mesh".to_string(), gltf_mesh_idx.into());
            nodes_json.push(nj.into());
            scene_nodes.push(node_idx.into());
        }
    }

    // Export instances as nodes reusing the submesh's glTF mesh index
    for inst in &asset.instances {
        let Some(&base_mesh_idx) = submesh_to_gltf_mesh.get(&inst.submesh) else {
            continue;
        };
        let mesh_idx = if let Some(ref override_mat) = inst.material
            && let Some(&midx) = mat_index.get(override_mat)
        {
            // Clone mesh JSON entry with overridden material index (reusing exact same accessors!)
            let mut cloned = meshes_json[base_mesh_idx].clone();
            if let JsonValue::Object(ref mut obj) = cloned {
                obj.insert(
                    "name".to_string(),
                    format!("{}_{}", inst.submesh, override_mat).into(),
                );
                if let Some(JsonValue::Array(prims)) = obj.get_mut("primitives")
                    && let Some(JsonValue::Object(p0)) = prims.first_mut()
                {
                    p0.insert("material".to_string(), midx.into());
                }
            }
            let new_idx = meshes_json.len();
            meshes_json.push(cloned);
            new_idx
        } else {
            base_mesh_idx
        };

        let q = Quat::from_euler_xyz(inst.rot_rad.x, inst.rot_rad.y, inst.rot_rad.z).normalized();
        let node_idx = nodes_json.len();
        let mut nj = BTreeMap::new();
        nj.insert("name".to_string(), inst.name.clone().into());
        nj.insert("mesh".to_string(), mesh_idx.into());
        nj.insert(
            "translation".to_string(),
            JsonValue::Array(inst.pos.to_array().into_iter().map(Into::into).collect()),
        );
        nj.insert(
            "rotation".to_string(),
            JsonValue::Array(q.to_array().into_iter().map(Into::into).collect()),
        );
        nj.insert(
            "scale".to_string(),
            JsonValue::Array(inst.scale.to_array().into_iter().map(Into::into).collect()),
        );
        nodes_json.push(nj.into());
        scene_nodes.push(node_idx.into());
    }

    pad4(&mut bin);

    let mut asset_hdr = BTreeMap::new();
    asset_hdr.insert("version".to_string(), "2.0".into());
    asset_hdr.insert("generator".to_string(), "blunder 0.1.0".into());

    let mut buffer_obj = BTreeMap::new();
    buffer_obj.insert("byteLength".to_string(), bin.len().into());
    if let Some(uri) = bin_uri {
        buffer_obj.insert("uri".to_string(), uri.into());
    }

    let mut scene_obj = BTreeMap::new();
    scene_obj.insert("name".to_string(), asset.name.clone().into());
    scene_obj.insert("nodes".to_string(), JsonValue::Array(scene_nodes));

    let mut root = BTreeMap::new();
    root.insert("asset".to_string(), asset_hdr.into());
    root.insert("scene".to_string(), 0usize.into());
    root.insert("scenes".to_string(), JsonValue::Array(vec![scene_obj.into()]));
    if !nodes_json.is_empty() {
        root.insert("nodes".to_string(), JsonValue::Array(nodes_json));
    }
    if !meshes_json.is_empty() {
        root.insert("meshes".to_string(), JsonValue::Array(meshes_json));
    }
    if !materials_json.is_empty() {
        root.insert("materials".to_string(), JsonValue::Array(materials_json));
    }
    if !accessors.is_empty() {
        root.insert("accessors".to_string(), JsonValue::Array(accessors));
    }
    if !buffer_views.is_empty() {
        root.insert("bufferViews".to_string(), JsonValue::Array(buffer_views));
    }
    if !bin.is_empty() {
        root.insert("buffers".to_string(), JsonValue::Array(vec![buffer_obj.into()]));
    }

    let json = if bin_uri.is_some() {
        JsonValue::Object(root).to_string_pretty()
    } else {
        JsonValue::Object(root).to_string_compact()
    };

    Ok(GltfOutput { json, bin })
}

/// Serialize an evaluated asset into a binary GLB byte vector.
pub fn build_glb_bytes(asset: &EvaluatedAsset) -> Result<Vec<u8>, String> {
    let gltf = build_gltf(asset, None)?;
    let mut json_bytes = gltf.json.into_bytes();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let mut bin_bytes = gltf.bin;
    while !bin_bytes.len().is_multiple_of(4) {
        bin_bytes.push(0);
    }

    let has_bin = !bin_bytes.is_empty();
    let total_len =
        12 + 8 + json_bytes.len() + if has_bin { 8 + bin_bytes.len() } else { 0 };
    let mut out = Vec::with_capacity(total_len);

    // 12-byte GLB header
    out.extend_from_slice(&0x46546C67u32.to_le_bytes()); // "glTF"
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());

    // JSON chunk
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes()); // "JSON"
    out.extend_from_slice(&json_bytes);

    // BIN chunk
    if has_bin {
        out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E4942u32.to_le_bytes()); // "BIN\0"
        out.extend_from_slice(&bin_bytes);
    }

    Ok(out)
}

pub fn write_glb(asset: &EvaluatedAsset, path: &Path) -> Result<(), String> {
    let bytes = build_glb_bytes(asset)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

pub fn write_gltf_separate(asset: &EvaluatedAsset, gltf_path: &Path) -> Result<(), String> {
    let bin_path = gltf_path.with_extension("bin");
    let bin_uri = bin_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "invalid gltf output path".to_string())?;
    let gltf = build_gltf(asset, Some(bin_uri))?;
    if let Some(parent) = gltf_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(gltf_path, gltf.json.as_bytes())
        .map_err(|e| format!("failed to write '{}': {e}", gltf_path.display()))?;
    if !gltf.bin.is_empty() {
        std::fs::write(&bin_path, &gltf.bin)
            .map_err(|e| format!("failed to write '{}': {e}", bin_path.display()))?;
    }
    Ok(())
}

fn pad4(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

fn push_buffer_view(
    views: &mut Vec<JsonValue>,
    byte_offset: usize,
    byte_length: usize,
    target: usize,
) -> usize {
    let idx = views.len();
    let mut m = BTreeMap::new();
    m.insert("buffer".to_string(), 0usize.into());
    m.insert("byteOffset".to_string(), byte_offset.into());
    m.insert("byteLength".to_string(), byte_length.into());
    m.insert("target".to_string(), target.into());
    views.push(m.into());
    idx
}

fn push_vec3_accessor(
    accs: &mut Vec<JsonValue>,
    bv: usize,
    count: usize,
    min_max: Option<([f32; 3], [f32; 3])>,
) -> usize {
    let idx = accs.len();
    let mut m = BTreeMap::new();
    m.insert("bufferView".to_string(), bv.into());
    m.insert("componentType".to_string(), 5126usize.into()); // FLOAT
    m.insert("count".to_string(), count.into());
    m.insert("type".to_string(), "VEC3".into());
    if let Some((min, max)) = min_max {
        m.insert(
            "min".to_string(),
            JsonValue::Array(min.into_iter().map(|v| (canon_f32(v) as f64).into()).collect()),
        );
        m.insert(
            "max".to_string(),
            JsonValue::Array(max.into_iter().map(|v| (canon_f32(v) as f64).into()).collect()),
        );
    }
    accs.push(m.into());
    idx
}

fn push_scalar_accessor(
    accs: &mut Vec<JsonValue>,
    bv: usize,
    count: usize,
    comp_type: usize,
) -> usize {
    let idx = accs.len();
    let mut m = BTreeMap::new();
    m.insert("bufferView".to_string(), bv.into());
    m.insert("componentType".to_string(), comp_type.into());
    m.insert("count".to_string(), count.into());
    m.insert("type".to_string(), "SCALAR".into());
    accs.push(m.into());
    idx
}
