//! Embedded 5x7 crisp bitmap font, exact 2D Euclidean Distance Transform (Felzenszwalb-Huttenlocher),
//! and LOD-aware non-overlapping face/corner/lattice label placement over the ID buffer (§3.4).

use std::collections::BTreeMap;

use crate::math::Vec2;
use crate::render::png::RgbaImage;

// ============================================================================
// EMBEDDED 5x7 BITMAP FONT (95 printable ASCII glyphs, 5 columns x 7 rows)
// ============================================================================

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'b' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E],
        'd' => [0x01, 0x01, 0x0D, 0x13, 0x11, 0x11, 0x0F],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'f' => [0x06, 0x09, 0x08, 0x1C, 0x08, 0x08, 0x08],
        'g' => [0x00, 0x0F, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'h' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x11],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x11, 0x11],
        'n' => [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'p' => [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10],
        'q' => [0x00, 0x00, 0x0D, 0x13, 0x0F, 0x01, 0x01],
        'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0E, 0x10, 0x0E, 0x01, 0x1E],
        't' => [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        'y' => [0x00, 0x00, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        ' ' => [0x00; 7],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F],
    }
}

pub fn text_size(text: &str, scale: i32) -> (i32, i32) {
    let chars = text.chars().count() as i32;
    if chars == 0 {
        return (0, 7 * scale);
    }
    ((chars * 6 - 1) * scale, 7 * scale)
}

pub fn draw_text(img: &mut RgbaImage, x: i32, y: i32, text: &str, scale: i32, fg: [u8; 4]) {
    let mut cx = x;
    for ch in text.chars() {
        let g = glyph_5x7(ch);
        for (row, &bits) in g.iter().enumerate() {
            for col in 0..5 {
                if (bits >> (4 - col)) & 1 != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cx + col * scale + sx;
                            let py = y + (row as i32) * scale + sy;
                            if px >= 0 && py >= 0 {
                                img.blend_pixel(px as u32, py as u32, fg);
                            }
                        }
                    }
                }
            }
        }
        cx += 6 * scale;
    }
}

/// Draw a label with a high-contrast pill box centered at `(cx, cy)`. Returns its bounding box `(x0, y0, x1, y1)`.
pub fn draw_badge(
    img: &mut RgbaImage,
    cx: i32,
    cy: i32,
    text: &str,
    scale: i32,
    bg: [u8; 4],
    fg: [u8; 4],
) -> [i32; 4] {
    let (tw, th) = text_size(text, scale);
    let pad_x = 3 * scale;
    let pad_y = 2 * scale;
    let bw = tw + pad_x * 2;
    let bh = th + pad_y * 2;
    let x0 = (cx - bw / 2).clamp(1, (img.width as i32 - bw - 1).max(1));
    let y0 = (cy - bh / 2).clamp(1, (img.height as i32 - bh - 1).max(1));
    img.fill_rect(x0 - 1, y0 - 1, bw + 2, bh + 2, [255, 255, 255, 190]);
    img.fill_rect(x0, y0, bw, bh, bg);
    draw_text(img, x0 + pad_x, y0 + pad_y, text, scale, fg);
    [x0 - 2, y0 - 2, x0 + bw + 2, y0 + bh + 2]
}

// ============================================================================
// EXACT 2D EUCLIDEAN DISTANCE TRANSFORM OVER ID BUFFER REGIONS
// ============================================================================

#[derive(Debug, Clone)]
pub struct FaceRegionInfo {
    pub face_id_val: u32, // 1-based ID buffer value
    pub visible_pixels: usize,
    pub best_px: u32,
    pub best_py: u32,
    pub max_inscribed_r: f64,
}

/// Analyze an ID buffer (`0` = background, `1..=N` = face table index + 1) and find for every
/// visible face its pixel count and the exact visible pixel farthest from its region boundary.
pub fn analyze_id_buffer_regions(id_buf: &[u32], width: u32, height: u32) -> BTreeMap<u32, FaceRegionInfo> {
    let w = width as usize;
    let h = height as usize;

    // Collect bounding boxes and pixel counts per visible face ID
    let mut bboxes: BTreeMap<u32, (usize, usize, usize, usize, usize)> = BTreeMap::new();
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let id = id_buf[row + x];
            if id == 0 {
                continue;
            }
            bboxes
                .entry(id)
                .and_modify(|b| {
                    b.0 = b.0.min(x);
                    b.1 = b.1.min(y);
                    b.2 = b.2.max(x);
                    b.3 = b.3.max(y);
                    b.4 += 1;
                })
                .or_insert((x, y, x, y, 1));
        }
    }

    let mut out = BTreeMap::new();
    for (id, (min_x, min_y, max_x, max_y, count)) in bboxes {
        // Pad bbox by 1 pixel of "outside" on all 4 sides so edges touching viewport border also have dist 1
        let rw = max_x - min_x + 3;
        let rh = max_y - min_y + 3;
        let inf = 1e12f64;
        let mut grid = vec![0.0f64; rw * rh];
        for y in 0..rh {
            for x in 0..rw {
                if x == 0 || y == 0 || x + 1 == rw || y + 1 == rh {
                    grid[y * rw + x] = 0.0;
                } else {
                    let gx = min_x + x - 1;
                    let gy = min_y + y - 1;
                    grid[y * rw + x] = if id_buf[gy * w + gx] == id { inf } else { 0.0 };
                }
            }
        }

        // Exact separable 2D squared Euclidean Distance Transform (Felzenszwalb-Huttenlocher)
        let max_dim = rw.max(rh);
        let mut f_buf = vec![0.0; max_dim];
        let mut d_buf = vec![0.0; max_dim];
        let mut v_buf = vec![0usize; max_dim];
        let mut z_buf = vec![0.0; max_dim + 1];

        // Columns
        for x in 0..rw {
            for y in 0..rh {
                f_buf[y] = grid[y * rw + x];
            }
            edt_1d(&f_buf[..rh], &mut d_buf[..rh], &mut v_buf, &mut z_buf);
            for y in 0..rh {
                grid[y * rw + x] = d_buf[y];
            }
        }
        // Rows
        let mut best_d2 = -1.0f64;
        let mut best_gx = min_x as u32;
        let mut best_gy = min_y as u32;
        for y in 1..rh - 1 {
            for x in 0..rw {
                f_buf[x] = grid[y * rw + x];
            }
            edt_1d(&f_buf[..rw], &mut d_buf[..rw], &mut v_buf, &mut z_buf);
            for (x, &dx_val) in d_buf.iter().enumerate().take(rw - 1).skip(1) {
                let gx = min_x + x - 1;
                let gy = min_y + y - 1;
                if id_buf[gy * w + gx] == id && dx_val > best_d2 {
                    best_d2 = dx_val;
                    best_gx = gx as u32;
                    best_gy = gy as u32;
                }
            }
        }

        out.insert(
            id,
            FaceRegionInfo {
                face_id_val: id,
                visible_pixels: count,
                best_px: best_gx,
                best_py: best_gy,
                max_inscribed_r: best_d2.max(0.0).sqrt(),
            },
        );
    }
    out
}

fn edt_1d(f: &[f64], d: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        loop {
            let vk = v[k];
            let s = ((f[q] + (q * q) as f64) - (f[vk] + (vk * vk) as f64))
                / (2.0 * (q as f64 - vk as f64));
            if s <= z[k] {
                if k == 0 {
                    v[0] = q;
                    z[1] = f64::INFINITY;
                    break;
                }
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f64::INFINITY;
                break;
            }
        }
    }
    let mut k = 0usize;
    for (q, dq) in d.iter_mut().enumerate().take(n) {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let diff = q as f64 - v[k] as f64;
        *dq = diff * diff + f[v[k]];
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelLod {
    Large,
    Medium,
    Small,
}

pub fn classify_label_lod(visible_pixels: usize, inscribed_r: f64) -> LabelLod {
    if visible_pixels >= 1600 && inscribed_r >= 18.0 {
        LabelLod::Large
    } else if visible_pixels >= 280 && inscribed_r >= 8.0 {
        LabelLod::Medium
    } else {
        LabelLod::Small
    }
}

pub fn rects_overlap(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

/// Draw corner markers (Large: digits `0..n-1`; Medium: highlighted dot at corner 0).
pub fn draw_face_corner_markers(
    img: &mut RgbaImage,
    lod: LabelLod,
    corners_2d: &[Vec2],
    anchor: Vec2,
) {
    if corners_2d.is_empty() {
        return;
    }
    match lod {
        LabelLod::Small => {}
        LabelLod::Medium => {
            // Pull corner 0 slightly toward anchor so the dot stays clearly inside the face
            let c0 = corners_2d[0];
            let p = c0 + (anchor - c0).normalized() * 6.0;
            let cx = p.x.round() as i32;
            let cy = p.y.round() as i32;
            img.fill_rect(cx - 3, cy - 3, 7, 7, [20, 20, 20, 230]);
            img.fill_rect(cx - 2, cy - 2, 5, 5, [255, 220, 40, 255]);
        }
        LabelLod::Large => {
            for (ci, &c) in corners_2d.iter().enumerate() {
                let p = c + (anchor - c).normalized() * 11.0;
                let cx = p.x.round() as i32;
                let cy = p.y.round() as i32;
                let bg = if ci == 0 {
                    [200, 120, 10, 235]
                } else {
                    [25, 30, 40, 215]
                };
                draw_badge(img, cx, cy, &ci.to_string(), 1, bg, [255, 255, 255, 255]);
            }
        }
    }
}
