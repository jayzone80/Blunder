//! Perspective & orthographic camera, preset views, auto-framing, projection, and ray generation.

use std::collections::BTreeMap;

use crate::export::json::JsonValue;
use crate::math::{Aabb, EPS, Mat4, Ray, Vec3, Vec4};

#[derive(Debug, Clone)]
pub struct Camera {
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub distance: f64,
    pub target: Vec3,
    pub fov_deg: f64,
    pub ortho: bool,
    pub ortho_half_height: f64,
    pub screen_offset: [f64; 2], // NDC x, y pan offset for reference matching
}

impl Camera {
    pub fn from_preset(preset: &str, bounds: Aabb, fov_deg: f64, ortho: bool) -> Result<Self, String> {
        let (yaw, pitch) = match preset.to_ascii_lowercase().as_str() {
            "front" => (0.0, 0.0),
            "back" => (180.0, 0.0),
            "right" => (90.0, 0.0),
            "left" => (-90.0, 0.0),
            "top" => (0.0, 89.5),
            "bottom" => (0.0, -89.5),
            "iso" | "iso_front" => (35.0, 25.0),
            "iso_back" => (-145.0, 25.0),
            other => {
                return Err(format!(
                    "unknown camera view preset '{other}' (valid: front, back, left, right, top, bottom, iso, iso_back)"
                ));
            }
        };
        Ok(Self::auto_frame(yaw, pitch, bounds, fov_deg, ortho))
    }

    pub fn auto_frame(yaw_deg: f64, pitch_deg: f64, bounds: Aabb, fov_deg: f64, ortho: bool) -> Self {
        let target = bounds.center();
        let r = bounds.radius().max(0.1);
        let half_fov = (fov_deg * 0.5).to_radians().max(0.05);
        let distance = (r / half_fov.sin()) * 1.25;
        let ortho_half_height = r * 1.25;
        Self {
            yaw_deg,
            pitch_deg,
            distance,
            target,
            fov_deg,
            ortho,
            ortho_half_height,
            screen_offset: [0.0, 0.0],
        }
    }

    pub fn eye(&self) -> Vec3 {
        let yaw = self.yaw_deg.to_radians();
        let pitch = self.pitch_deg.to_radians();
        let cp = pitch.cos();
        // yaw = 0 -> camera on +Z looking at origin (asset faces +Z!)
        let dir = Vec3::new(yaw.sin() * cp, pitch.sin(), yaw.cos() * cp);
        self.target + dir * self.distance
    }

    pub fn view_matrix(&self) -> Mat4 {
        let eye = self.eye();
        let forward = (self.target - eye).normalized();
        let up = if forward.y.abs() > 0.999 {
            // Looking straight down/up: use -Z or +Z as screen up
            if forward.y < 0.0 {
                Vec3::new(0.0, 0.0, -1.0)
            } else {
                Vec3::Z
            }
        } else {
            Vec3::Y
        };
        Mat4::look_at(eye, self.target, up)
    }

    pub fn proj_matrix(&self, width: u32, height: u32) -> Mat4 {
        let aspect = (width.max(1) as f64) / (height.max(1) as f64);
        let near = (self.distance * 0.01).max(1e-3);
        let far = (self.distance * 20.0).max(50.0);
        let mut p = if self.ortho {
            let hh = self.ortho_half_height.max(1e-3);
            let hw = hh * aspect;
            Mat4::orthographic(-hw, hw, -hh, hh, -far, far)
        } else {
            Mat4::perspective(self.fov_deg.to_radians(), aspect, near, far)
        };
        // Apply NDC screen offset for camera matching
        p.m[0][3] += self.screen_offset[0] * 2.0;
        p.m[1][3] += self.screen_offset[1] * 2.0;
        p
    }

    pub fn view_proj(&self, width: u32, height: u32) -> Mat4 {
        self.proj_matrix(width, height) * self.view_matrix()
    }

    /// Project a 3D world point to pixel coordinates `(px, py, ndc_z)`.
    /// Pixel `(0, 0)` is top-left; pixel center is `(x + 0.5, y + 0.5)`.
    pub fn project_world(&self, p: Vec3, width: u32, height: u32) -> Option<(f64, f64, f64)> {
        let vp = self.view_proj(width, height);
        let clip = vp.mul_vec4(Vec4::new(p.x, p.y, p.z, 1.0));
        if clip.w.abs() < EPS || clip.w < 0.0 {
            return None;
        }
        let ndc_x = clip.x / clip.w;
        let ndc_y = clip.y / clip.w;
        let ndc_z = clip.z / clip.w;
        let px = (ndc_x + 1.0) * 0.5 * (width as f64);
        let py = (1.0 - ndc_y) * 0.5 * (height as f64);
        Some((px, py, ndc_z))
    }

    /// Unproject a pixel coordinate `(px, py)` (in viewport-local coordinates) into a world-space Ray.
    pub fn pixel_to_ray(&self, px: f64, py: f64, width: u32, height: u32) -> Ray {
        let ndc_x = (px / (width as f64)) * 2.0 - 1.0;
        let ndc_y = 1.0 - (py / (height as f64)) * 2.0;
        let vp = self.view_proj(width, height);
        let inv = vp.inverse().unwrap_or(Mat4::IDENTITY);
        let p_near = inv.mul_point(Vec3::new(ndc_x, ndc_y, -1.0));
        let p_far = inv.mul_point(Vec3::new(ndc_x, ndc_y, 1.0));
        Ray::new(p_near, p_far - p_near)
    }

    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("yaw_deg".to_string(), self.yaw_deg.into());
        m.insert("pitch_deg".to_string(), self.pitch_deg.into());
        m.insert("distance".to_string(), self.distance.into());
        m.insert(
            "target".to_string(),
            JsonValue::Array(self.target.to_array().into_iter().map(Into::into).collect()),
        );
        m.insert("fov_deg".to_string(), self.fov_deg.into());
        m.insert("ortho".to_string(), self.ortho.into());
        m.insert("ortho_half_height".to_string(), self.ortho_half_height.into());
        m.insert(
            "screen_offset".to_string(),
            JsonValue::Array(vec![
                self.screen_offset[0].into(),
                self.screen_offset[1].into(),
            ]),
        );
        m.into()
    }

    pub fn from_json(v: &JsonValue) -> Result<Self, String> {
        let target_arr = v
            .get("target")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| "camera JSON missing 'target'".to_string())?;
        if target_arr.len() != 3 {
            return Err("camera target must have 3 floats".to_string());
        }
        let target = Vec3::new(
            target_arr[0].as_f64().unwrap_or(0.0),
            target_arr[1].as_f64().unwrap_or(0.0),
            target_arr[2].as_f64().unwrap_or(0.0),
        );
        let off = v
            .get("screen_offset")
            .and_then(JsonValue::as_array)
            .map(|a| {
                [
                    a.first().and_then(JsonValue::as_f64).unwrap_or(0.0),
                    a.get(1).and_then(JsonValue::as_f64).unwrap_or(0.0),
                ]
            })
            .unwrap_or([0.0, 0.0]);
        Ok(Self {
            yaw_deg: v.get("yaw_deg").and_then(JsonValue::as_f64).unwrap_or(35.0),
            pitch_deg: v.get("pitch_deg").and_then(JsonValue::as_f64).unwrap_or(25.0),
            distance: v.get("distance").and_then(JsonValue::as_f64).unwrap_or(2.0),
            target,
            fov_deg: v.get("fov_deg").and_then(JsonValue::as_f64).unwrap_or(45.0),
            ortho: v.get("ortho").and_then(JsonValue::as_bool).unwrap_or(false),
            ortho_half_height: v
                .get("ortho_half_height")
                .and_then(JsonValue::as_f64)
                .unwrap_or(1.0),
            screen_offset: off,
        })
    }
}
