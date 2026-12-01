//! Deterministic CPU triangle & line software rasterizer with exact 24-bit ID buffer parity.

use crate::math::{Mat4, Vec3, Vec4};
use crate::render::png::RgbaImage;

#[derive(Debug, Clone)]
pub struct RasterTri {
    pub p: [Vec3; 3],
    pub n: [Vec3; 3],
    pub face_id_val: u32, // 1-based face table index
    pub base_color: [f64; 3],
    pub metallic: f64,
    pub roughness: f64,
    pub vert_weights: [f64; 3],
    pub issue_level: u8, // 0=none, 1=warn, 2=error
    pub faded: bool,
}

pub struct Framebuffer {
    pub width: u32,
    pub height: u32,
    pub color: RgbaImage,
    pub depth: Vec<f32>,
    pub id_buf: Vec<u32>,
}

impl Framebuffer {
    pub fn new(width: u32, height: u32, bg: [u8; 4]) -> Self {
        let len = (width as usize) * (height as usize);
        Self {
            width,
            height,
            color: RgbaImage::new(width, height, bg),
            depth: vec![f32::INFINITY; len],
            id_buf: vec![0u32; len],
        }
    }

    /// Downsample an `ssaa x ssaa` super-sampled color image cleanly to `(width/ssaa, height/ssaa)`.
    pub fn downsample_color(&self, ssaa: u32) -> RgbaImage {
        if ssaa <= 1 {
            return self.color.clone();
        }
        let ow = self.width / ssaa;
        let oh = self.height / ssaa;
        let mut out = RgbaImage::new(ow, oh, [0, 0, 0, 255]);
        let div = ssaa * ssaa;
        for y in 0..oh {
            for x in 0..ow {
                let mut sum = [0u32; 4];
                for sy in 0..ssaa {
                    for sx in 0..ssaa {
                        let px = self.color.get_pixel(x * ssaa + sx, y * ssaa + sy);
                        for c in 0..4 {
                            sum[c] += px[c] as u32;
                        }
                    }
                }
                out.set_pixel(
                    x,
                    y,
                    [
                        ((sum[0] + div / 2) / div) as u8,
                        ((sum[1] + div / 2) / div) as u8,
                        ((sum[2] + div / 2) / div) as u8,
                        ((sum[3] + div / 2) / div) as u8,
                    ],
                );
            }
        }
        out
    }
}

/// Top-left edge-function rasterizer for a single triangle.
/// `shade_fn(barycentric, world_pos, world_n, is_backface)` computes the RGBA pixel.
#[allow(clippy::too_many_arguments)]
pub fn rasterize_triangle<F>(
    fb: &mut Framebuffer,
    tri: &RasterTri,
    vp: &Mat4,
    cull_backfaces: bool,
    write_color: bool,
    write_id: bool,
    mut shade_fn: F,
) where
    F: FnMut([f64; 3], Vec3, Vec3, bool) -> [u8; 4],
{
    let w = fb.width as f64;
    let h = fb.height as f64;

    let mut clip = [Vec4::default(); 3];
    for i in 0..3 {
        clip[i] = vp.mul_vec4(Vec4::new(tri.p[i].x, tri.p[i].y, tri.p[i].z, 1.0));
        // Near-plane trivial reject if behind camera (w <= 1e-6)
        if clip[i].w <= 1e-6 {
            return;
        }
    }

    let mut sx = [0.0f64; 3];
    let mut sy = [0.0f64; 3];
    let mut sz = [0.0f64; 3];
    let mut inv_w = [0.0f64; 3];
    for i in 0..3 {
        let iw = 1.0 / clip[i].w;
        inv_w[i] = iw;
        let ndc_x = clip[i].x * iw;
        let ndc_y = clip[i].y * iw;
        let ndc_z = clip[i].z * iw;
        sx[i] = (ndc_x + 1.0) * 0.5 * w;
        sy[i] = (1.0 - ndc_y) * 0.5 * h;
        sz[i] = ndc_z;
    }

    // Signed 2x screen area in Y-down screen coordinates:
    // Because Y is inverted (down), CCW in NDC (+Y up) becomes NEGATIVE signed area in Y-down screen space!
    let area2 = edge_fn(sx[0], sy[0], sx[1], sy[1], sx[2], sy[2]);
    if area2.abs() < 1e-9 {
        return;
    }
    let is_backface = area2 > 0.0;
    if is_backface && cull_backfaces {
        return;
    }

    // Flip winding sign so edge functions are >= 0 inside the triangle
    let sign = if area2 < 0.0 { -1.0 } else { 1.0 };
    let inv_area = 1.0 / (area2 * sign);

    let min_x = sx[0].min(sx[1]).min(sx[2]).floor().max(0.0) as i32;
    let max_x = sx[0]
        .max(sx[1])
        .max(sx[2])
        .ceil()
        .min(w - 1.0) as i32;
    let min_y = sy[0].min(sy[1]).min(sy[2]).floor().max(0.0) as i32;
    let max_y = sy[0]
        .max(sy[1])
        .max(sy[2])
        .ceil()
        .min(h - 1.0) as i32;
    if min_x > max_x || min_y > max_y {
        return;
    }

    // Top-left tie-breaker bias so shared edges between adjacent triangles never double-draw or crack
    let tl0 = is_top_left(sx[1], sy[1], sx[2], sy[2], sign);
    let tl1 = is_top_left(sx[2], sy[2], sx[0], sy[0], sign);
    let tl2 = is_top_left(sx[0], sy[0], sx[1], sy[1], sign);

    let fbw = fb.width as usize;

    for py in min_y..=max_y {
        let cy = py as f64 + 0.5;
        for px in min_x..=max_x {
            let cx = px as f64 + 0.5;
            let e0 = edge_fn(sx[1], sy[1], sx[2], sy[2], cx, cy) * sign;
            let e1 = edge_fn(sx[2], sy[2], sx[0], sy[0], cx, cy) * sign;
            let e2 = edge_fn(sx[0], sy[0], sx[1], sy[1], cx, cy) * sign;

            if (e0 > 0.0 || (e0 == 0.0 && tl0))
                && (e1 > 0.0 || (e1 == 0.0 && tl1))
                && (e2 > 0.0 || (e2 == 0.0 && tl2))
            {
                let b0 = e0 * inv_area;
                let b1 = e1 * inv_area;
                let b2 = e2 * inv_area;

                let z = (b0 * sz[0] + b1 * sz[1] + b2 * sz[2]) as f32;
                if z < -1.0 || z > 1.0 {
                    continue;
                }
                let idx = (py as usize) * fbw + (px as usize);
                if z < fb.depth[idx] {
                    fb.depth[idx] = z;
                    if write_id {
                        fb.id_buf[idx] = tri.face_id_val;
                    }
                    if write_color {
                        // Perspective-correct interpolation
                        let pw0 = b0 * inv_w[0];
                        let pw1 = b1 * inv_w[1];
                        let pw2 = b2 * inv_w[2];
                        let sum_w = pw0 + pw1 + pw2;
                        let (w0, w1, w2) = if sum_w > 1e-12 {
                            (pw0 / sum_w, pw1 / sum_w, pw2 / sum_w)
                        } else {
                            (b0, b1, b2)
                        };
                        let world_p = tri.p[0] * w0 + tri.p[1] * w1 + tri.p[2] * w2;
                        let world_n = (tri.n[0] * w0 + tri.n[1] * w1 + tri.n[2] * w2).normalized();
                        let col = shade_fn([w0, w1, w2], world_p, world_n, is_backface);
                        fb.color.set_pixel(px as u32, py as u32, col);
                    }
                }
            }
        }
    }
}

#[inline]
fn edge_fn(ax: f64, ay: f64, bx: f64, by: f64, px: f64, py: f64) -> f64 {
    (bx - ax) * (py - ay) - (by - ay) * (px - ax)
}

#[inline]
fn is_top_left(ax: f64, ay: f64, bx: f64, by: f64, sign: f64) -> bool {
    let dy = (by - ay) * sign;
    let dx = (bx - ax) * sign;
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}

/// Draw a 3D depth-tested line segment with a tiny depth bias so wireframe edges sit cleanly on surfaces.
#[allow(clippy::too_many_arguments)]
pub fn draw_line_3d(
    fb: &mut Framebuffer,
    p0: Vec3,
    p1: Vec3,
    vp: &Mat4,
    color: [u8; 4],
    depth_test: bool,
    depth_bias: f32,
    thickness: i32,
) {
    let c0 = vp.mul_vec4(Vec4::new(p0.x, p0.y, p0.z, 1.0));
    let c1 = vp.mul_vec4(Vec4::new(p1.x, p1.y, p1.z, 1.0));
    if c0.w <= 1e-6 || c1.w <= 1e-6 {
        return;
    }
    let w = fb.width as f64;
    let h = fb.height as f64;
    let x0 = ((c0.x / c0.w) + 1.0) * 0.5 * w;
    let y0 = (1.0 - (c0.y / c0.w)) * 0.5 * h;
    let z0 = (c0.z / c0.w) as f32;
    let x1 = ((c1.x / c1.w) + 1.0) * 0.5 * w;
    let y1 = (1.0 - (c1.y / c1.w)) * 0.5 * h;
    let z1 = (c1.z / c1.w) as f32;

    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs()).ceil().min(4096.0) as i32;
    if steps == 0 {
        return;
    }
    let fbw = fb.width as usize;
    let half_t = thickness / 2;
    for s in 0..=steps {
        let t = (s as f64) / (steps as f64);
        let px = (x0 + dx * t).round() as i32;
        let py = (y0 + dy * t).round() as i32;
        let z = z0 + (z1 - z0) * (t as f32) - depth_bias;
        if px < 0 || py < 0 || px >= fb.width as i32 || py >= fb.height as i32 {
            continue;
        }
        if depth_test {
            let idx = (py as usize) * fbw + (px as usize);
            if z > fb.depth[idx] {
                continue;
            }
        }
        for oy in -half_t..=half_t {
            for ox in -half_t..=half_t {
                let qx = px + ox;
                let qy = py + oy;
                if qx >= 0 && qy >= 0 && qx < fb.width as i32 && qy < fb.height as i32 {
                    fb.color.blend_pixel(qx as u32, qy as u32, color);
                }
            }
        }
    }
}

/// Draw a 2D line directly on an `RgbaImage`.
pub fn draw_line_2d(
    img: &mut RgbaImage,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    color: [u8; 4],
    thickness: i32,
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs()).ceil().min(4096.0) as i32;
    if steps == 0 {
        return;
    }
    let half_t = thickness / 2;
    for s in 0..=steps {
        let t = (s as f64) / (steps as f64);
        let px = (x0 + dx * t).round() as i32;
        let py = (y0 + dy * t).round() as i32;
        for oy in -half_t..=half_t {
            for ox in -half_t..=half_t {
                let qx = px + ox;
                let qy = py + oy;
                if qx >= 0 && qy >= 0 && qx < img.width as i32 && qy < img.height as i32 {
                    img.blend_pixel(qx as u32, qy as u32, color);
                }
            }
        }
    }
}
