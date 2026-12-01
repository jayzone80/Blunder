//! Render sidecar (`.meta.json`) and saved-camera preset (`.cameras.json`) serialization.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::export::json::{JsonValue, parse_json};
use crate::render::camera::Camera;

#[derive(Debug, Clone)]
pub struct SidecarFaceEntry {
    pub id_val: u32, // 1-based ID buffer value
    pub alias: Option<String>,
    pub labeled: bool,
    pub submesh: String,
    pub stable_id: String,
    pub created_by_op: Option<String>,
    pub visible_pixels: usize,
    pub label_px: Option<[u32; 2]>,
}

#[derive(Debug, Clone)]
pub struct SidecarLatticeLabel {
    pub label: String,
    pub lattice: String,
    pub coords: [usize; 3],
    pub px: [f64; 2],
}

#[derive(Debug, Clone)]
pub struct SidecarView {
    pub name: String,
    pub viewport: [u32; 4], // [x, y, width, height] in full image
    pub camera: Camera,
    pub face_table: Vec<SidecarFaceEntry>,
    pub visible_aliases: Vec<String>,
    pub lattice_labels: Vec<SidecarLatticeLabel>,
}

#[derive(Debug, Clone)]
pub struct RenderSidecar {
    pub asset: String,
    pub geometry_hash: String,
    pub width: u32,
    pub height: u32,
    pub only: Vec<String>,
    pub hide: Vec<String>,
    pub views: Vec<SidecarView>,
}

impl RenderSidecar {
    pub fn sidecar_path_for(png_path: &Path) -> PathBuf {
        let mut p = png_path.as_os_str().to_os_string();
        if png_path.extension().and_then(|e| e.to_str()) == Some("png") {
            let mut pb = png_path.to_path_buf();
            pb.set_extension("meta.json");
            return pb;
        }
        p.push(".meta.json");
        PathBuf::from(p)
    }

    pub fn to_json(&self) -> JsonValue {
        let mut root = BTreeMap::new();
        root.insert("asset".to_string(), self.asset.clone().into());
        root.insert("geometry_hash".to_string(), self.geometry_hash.clone().into());
        root.insert("width".to_string(), self.width.into());
        root.insert("height".to_string(), self.height.into());
        root.insert(
            "only".to_string(),
            JsonValue::Array(self.only.iter().cloned().map(Into::into).collect()),
        );
        root.insert(
            "hide".to_string(),
            JsonValue::Array(self.hide.iter().cloned().map(Into::into).collect()),
        );

        let views_arr: Vec<JsonValue> = self
            .views
            .iter()
            .map(|v| {
                let mut vm = BTreeMap::new();
                vm.insert("name".to_string(), v.name.clone().into());
                vm.insert(
                    "viewport".to_string(),
                    JsonValue::Array(v.viewport.into_iter().map(Into::into).collect()),
                );
                vm.insert("camera".to_string(), v.camera.to_json());
                vm.insert(
                    "visible_aliases".to_string(),
                    JsonValue::Array(v.visible_aliases.iter().cloned().map(Into::into).collect()),
                );
                let ft: Vec<JsonValue> = v
                    .face_table
                    .iter()
                    .map(|f| {
                        let mut fm = BTreeMap::new();
                        fm.insert("id_val".to_string(), f.id_val.into());
                        if let Some(ref al) = f.alias {
                            fm.insert("alias".to_string(), al.clone().into());
                        }
                        fm.insert("labeled".to_string(), f.labeled.into());
                        fm.insert("submesh".to_string(), f.submesh.clone().into());
                        fm.insert("stable_id".to_string(), f.stable_id.clone().into());
                        if let Some(ref op) = f.created_by_op {
                            fm.insert("created_by_op".to_string(), op.clone().into());
                        }
                        fm.insert("visible_pixels".to_string(), f.visible_pixels.into());
                        if let Some(lp) = f.label_px {
                            fm.insert(
                                "label_px".to_string(),
                                JsonValue::Array(vec![lp[0].into(), lp[1].into()]),
                            );
                        }
                        fm.into()
                    })
                    .collect();
                vm.insert("face_table".to_string(), JsonValue::Array(ft));
                if !v.lattice_labels.is_empty() {
                    let ll: Vec<JsonValue> = v
                        .lattice_labels
                        .iter()
                        .map(|l| {
                            let mut lm = BTreeMap::new();
                            lm.insert("label".to_string(), l.label.clone().into());
                            lm.insert("lattice".to_string(), l.lattice.clone().into());
                            lm.insert(
                                "coords".to_string(),
                                JsonValue::Array(l.coords.into_iter().map(Into::into).collect()),
                            );
                            lm.insert(
                                "px".to_string(),
                                JsonValue::Array(vec![l.px[0].into(), l.px[1].into()]),
                            );
                            lm.into()
                        })
                        .collect();
                    vm.insert("lattice_labels".to_string(), JsonValue::Array(ll));
                }
                vm.into()
            })
            .collect();
        root.insert("views".to_string(), JsonValue::Array(views_arr));
        root.into()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let s = self.to_json().to_string_pretty();
        std::fs::write(path, s)
            .map_err(|e| format!("failed to write sidecar '{}': {e}", path.display()))
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let s = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read sidecar '{}': {e}", path.display()))?;
        let v = parse_json(&s)?;
        Self::from_json(&v)
    }

    pub fn from_json(v: &JsonValue) -> Result<Self, String> {
        let asset = v
            .get("asset")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        let geometry_hash = v
            .get("geometry_hash")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| "sidecar missing 'geometry_hash'".to_string())?
            .to_string();
        let width = v.get("width").and_then(JsonValue::as_usize).unwrap_or(800) as u32;
        let height = v.get("height").and_then(JsonValue::as_usize).unwrap_or(600) as u32;
        let only = v
            .get("only")
            .and_then(JsonValue::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let hide = v
            .get("hide")
            .and_then(JsonValue::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        let views_arr = v
            .get("views")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| "sidecar missing 'views'".to_string())?;
        let mut views = Vec::new();
        for vj in views_arr {
            let name = vj
                .get("name")
                .and_then(JsonValue::as_str)
                .unwrap_or("view")
                .to_string();
            let vp_arr = vj
                .get("viewport")
                .and_then(JsonValue::as_array)
                .ok_or_else(|| "sidecar view missing 'viewport'".to_string())?;
            let viewport = [
                vp_arr.first().and_then(JsonValue::as_usize).unwrap_or(0) as u32,
                vp_arr.get(1).and_then(JsonValue::as_usize).unwrap_or(0) as u32,
                vp_arr
                    .get(2)
                    .and_then(JsonValue::as_usize)
                    .unwrap_or(width as usize) as u32,
                vp_arr
                    .get(3)
                    .and_then(JsonValue::as_usize)
                    .unwrap_or(height as usize) as u32,
            ];
            let camera = Camera::from_json(
                vj.get("camera")
                    .ok_or_else(|| "sidecar view missing 'camera'".to_string())?,
            )?;
            let visible_aliases = vj
                .get("visible_aliases")
                .and_then(JsonValue::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let face_table = vj
                .get("face_table")
                .and_then(JsonValue::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|fj| SidecarFaceEntry {
                            id_val: fj.get("id_val").and_then(JsonValue::as_usize).unwrap_or(0)
                                as u32,
                            alias: fj.get("alias").and_then(JsonValue::as_str).map(String::from),
                            labeled: fj.get("labeled").and_then(JsonValue::as_bool).unwrap_or(false),
                            submesh: fj
                                .get("submesh")
                                .and_then(JsonValue::as_str)
                                .unwrap_or("")
                                .to_string(),
                            stable_id: fj
                                .get("stable_id")
                                .and_then(JsonValue::as_str)
                                .unwrap_or("")
                                .to_string(),
                            created_by_op: fj
                                .get("created_by_op")
                                .and_then(JsonValue::as_str)
                                .map(String::from),
                            visible_pixels: fj
                                .get("visible_pixels")
                                .and_then(JsonValue::as_usize)
                                .unwrap_or(0),
                            label_px: fj.get("label_px").and_then(JsonValue::as_array).map(|a| {
                                [
                                    a.first().and_then(JsonValue::as_usize).unwrap_or(0) as u32,
                                    a.get(1).and_then(JsonValue::as_usize).unwrap_or(0) as u32,
                                ]
                            }),
                        })
                        .collect()
                })
                .unwrap_or_default();

            views.push(SidecarView {
                name,
                viewport,
                camera,
                face_table,
                visible_aliases,
                lattice_labels: Vec::new(),
            });
        }

        Ok(Self {
            asset,
            geometry_hash,
            width,
            height,
            only,
            hide,
            views,
        })
    }
}

/// Camera presets persisted alongside an asset (`<asset>.cameras.json`).
pub fn camera_store_path(blu_path: &Path) -> PathBuf {
    let mut pb = blu_path.to_path_buf();
    pb.set_extension("cameras.json");
    pb
}

pub fn load_saved_cameras(blu_path: &Path) -> BTreeMap<String, Camera> {
    let path = camera_store_path(blu_path);
    let Ok(s) = std::fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    let Ok(JsonValue::Object(map)) = parse_json(&s) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (k, v) in map {
        if let Ok(cam) = Camera::from_json(&v) {
            out.insert(k, cam);
        }
    }
    out
}

pub fn save_named_camera(blu_path: &Path, name: &str, cam: &Camera) -> Result<PathBuf, String> {
    let path = camera_store_path(blu_path);
    let mut cams = load_saved_cameras(blu_path);
    cams.insert(name.to_string(), cam.clone());
    let mut obj = BTreeMap::new();
    for (k, c) in cams {
        obj.insert(k, c.to_json());
    }
    std::fs::write(&path, JsonValue::Object(obj).to_string_pretty())
        .map_err(|e| format!("failed to save camera presets to '{}': {e}", path.display()))?;
    Ok(path)
}
