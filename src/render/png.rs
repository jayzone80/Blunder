//! Pure-Rust PNG encoder (zlib + DEFLATE fixed-Huffman LZ77) and decoder (full RFC 1951 inflate
//! supporting stored, fixed, and dynamic Huffman blocks + all 5 scanline filters, 8-bit RGB/RGBA/Gray).

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>, // RGBA8, row-major top-to-bottom
}

impl RgbaImage {
    pub fn new(width: u32, height: u32, bg: [u8; 4]) -> Self {
        let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
        for px in pixels.as_chunks_mut::<4>().0 {
            *px = bg;
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    #[inline]
    pub fn get_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        [
            self.pixels[idx],
            self.pixels[idx + 1],
            self.pixels[idx + 2],
            self.pixels[idx + 3],
        ]
    }

    #[inline]
    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x < self.width && y < self.height {
            let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
            self.pixels[idx..idx + 4].copy_from_slice(&rgba);
        }
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x >= self.width || y >= self.height || rgba[3] == 0 {
            return;
        }
        if rgba[3] == 255 {
            self.set_pixel(x, y, rgba);
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let a = rgba[3] as f32 / 255.0;
        let inv = 1.0 - a;
        for c in 0..3 {
            let dst = self.pixels[idx + c] as f32;
            let src = rgba[c] as f32;
            self.pixels[idx + c] = (src * a + dst * inv).round().clamp(0.0, 255.0) as u8;
        }
        self.pixels[idx + 3] = 255;
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, rgba: [u8; 4]) {
        let x0 = x.max(0) as u32;
        let y0 = y.max(0) as u32;
        let x1 = (x + w).min(self.width as i32).max(0) as u32;
        let y1 = (y + h).min(self.height as i32).max(0) as u32;
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend_pixel(px, py, rgba);
            }
        }
    }

    pub fn blit(&mut self, dst_x: u32, dst_y: u32, src: &RgbaImage) {
        for sy in 0..src.height {
            if dst_y + sy >= self.height {
                break;
            }
            for sx in 0..src.width {
                if dst_x + sx >= self.width {
                    break;
                }
                self.set_pixel(dst_x + sx, dst_y + sy, src.get_pixel(sx, sy));
            }
        }
    }

    pub fn resize_bilinear(&self, new_w: u32, new_h: u32) -> RgbaImage {
        if self.width == new_w && self.height == new_h {
            return self.clone();
        }
        let mut out = RgbaImage::new(new_w, new_h, [0, 0, 0, 255]);
        let sx_scale = (self.width as f64) / (new_w.max(1) as f64);
        let sy_scale = (self.height as f64) / (new_h.max(1) as f64);
        for y in 0..new_h {
            let fy = ((y as f64 + 0.5) * sy_scale - 0.5).clamp(0.0, (self.height - 1) as f64);
            let y0 = fy.floor() as u32;
            let y1 = (y0 + 1).min(self.height - 1);
            let ty = fy - y0 as f64;
            for x in 0..new_w {
                let fx = ((x as f64 + 0.5) * sx_scale - 0.5).clamp(0.0, (self.width - 1) as f64);
                let x0 = fx.floor() as u32;
                let x1 = (x0 + 1).min(self.width - 1);
                let tx = fx - x0 as f64;
                let c00 = self.get_pixel(x0, y0);
                let c10 = self.get_pixel(x1, y0);
                let c01 = self.get_pixel(x0, y1);
                let c11 = self.get_pixel(x1, y1);
                let mut res = [0u8; 4];
                for c in 0..4 {
                    let top = c00[c] as f64 * (1.0 - tx) + c10[c] as f64 * tx;
                    let bot = c01[c] as f64 * (1.0 - tx) + c11[c] as f64 * tx;
                    res[c] = (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8;
                }
                out.set_pixel(x, y, res);
            }
        }
        out
    }

    pub fn save_png(&self, path: &Path) -> Result<(), String> {
        let bytes = encode_png(self);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, bytes)
            .map_err(|e| format!("failed to write PNG '{}': {e}", path.display()))
    }

    pub fn load_png(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path)
            .map_err(|e| format!("failed to read PNG '{}': {e}", path.display()))?;
        decode_png(&bytes)
    }
}

const PNG_SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

// ============================================================================
// CRC-32 & Adler-32
// ============================================================================

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + b as u32) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let c = crc32(&out[crc_start..]);
    out.extend_from_slice(&c.to_be_bytes());
}

// ============================================================================
// PNG ENCODER (Sub-filtered scanlines + zlib fixed-Huffman LZ77)
// ============================================================================

pub fn encode_png(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&PNG_SIG);

    // IHDR: 8-bit RGBA (color type 6)
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&img.width.to_be_bytes());
    ihdr.extend_from_slice(&img.height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // deflate
    ihdr.push(0); // adaptive filter
    ihdr.push(0); // non-interlaced
    write_chunk(&mut out, b"IHDR", &ihdr);

    // Build filtered scanlines using Sub filter (filter type 1) for strong compression on flat/shaded regions
    let stride = (img.width as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * (img.height as usize));
    for y in 0..img.height as usize {
        raw.push(1); // Sub filter
        let row = &img.pixels[y * stride..(y + 1) * stride];
        for i in 0..stride {
            let left = if i >= 4 { row[i - 4] } else { 0 };
            raw.push(row[i].wrapping_sub(left));
        }
    }

    let compressed = zlib_compress_fixed(&raw);
    write_chunk(&mut out, b"IDAT", &compressed);
    write_chunk(&mut out, b"IEND", &[]);
    out
}

struct BitWriter {
    buf: Vec<u8>,
    cur: u64,
    bits: u32,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            cur: 0,
            bits: 0,
        }
    }

    fn write_bits_lsb(&mut self, val: u32, count: u32) {
        self.cur |= (val as u64) << self.bits;
        self.bits += count;
        while self.bits >= 8 {
            self.buf.push((self.cur & 0xFF) as u8);
            self.cur >>= 8;
            self.bits -= 8;
        }
    }

    /// Huffman codes in DEFLATE are written MSB-first (reversed bit order in LSB stream).
    fn write_huff(&mut self, code: u16, len: u32) {
        let mut rev = 0u32;
        for i in 0..len {
            if (code >> (len - 1 - i)) & 1 != 0 {
                rev |= 1 << i;
            }
        }
        self.write_bits_lsb(rev, len);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.buf.push((self.cur & 0xFF) as u8);
        }
        self.buf
    }
}

fn fixed_lit_code(sym: u16) -> (u16, u32) {
    if sym <= 143 {
        (0b0011_0000 + sym, 8)
    } else if sym <= 255 {
        (0b1_1001_0000 + (sym - 144), 9)
    } else if sym <= 279 {
        (sym - 256, 7)
    } else {
        (0b1100_0000 + (sym - 280), 8)
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn encode_len(len: usize) -> (u16, u32, u32) {
    let l = len as u16;
    if l == 258 {
        return (285, 0, 0);
    }
    let mut idx = 27;
    while idx > 0 && LEN_BASE[idx] > l {
        idx -= 1;
    }
    (257 + idx as u16, (l - LEN_BASE[idx]) as u32, LEN_EXTRA[idx] as u32)
}

fn encode_dist(dist: usize) -> (u16, u32, u32) {
    let d = dist as u16;
    let mut idx = 29;
    while idx > 0 && DIST_BASE[idx] > d {
        idx -= 1;
    }
    (idx as u16, (d - DIST_BASE[idx]) as u32, DIST_EXTRA[idx] as u32)
}

fn zlib_compress_fixed(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(0x78); // CMF: deflate, 32K window
    out.push(0x01); // FLG: fastest, valid FCHECK ((0x78*256 + 0x01) % 31 == 0)

    let mut bw = BitWriter::new();
    bw.write_bits_lsb(1, 1); // BFINAL = 1
    bw.write_bits_lsb(1, 2); // BTYPE = 01 (fixed Huffman)

    // Simple deterministic hash table for fast LZ77 matches (3-byte hash -> last position)
    const HASH_BITS: usize = 15;
    const HASH_SIZE: usize = 1 << HASH_BITS;
    let mut head = vec![u32::MAX; HASH_SIZE];
    let mut pos = 0usize;
    let n = data.len();

    let hash3 = |i: usize| -> usize {
        let v = ((data[i] as usize) << 10) ^ ((data[i + 1] as usize) << 5) ^ (data[i + 2] as usize);
        (v.wrapping_mul(2654435761)) >> (usize::BITS as usize - HASH_BITS)
    };

    while pos < n {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;

        if pos + 3 <= n {
            let h = hash3(pos);
            let prev = head[h];
            head[h] = pos as u32;
            if prev != u32::MAX {
                let p = prev as usize;
                let dist = pos - p;
                if dist <= 32768 {
                    let max_l = (n - pos).min(258);
                    let mut l = 0;
                    while l < max_l && data[p + l] == data[pos + l] {
                        l += 1;
                    }
                    if l >= 3 {
                        best_len = l;
                        best_dist = dist;
                    }
                }
            }
        }

        // Also check 1-byte / 4-byte RLE (huge win for solid/Sub-filtered scanlines!)
        for &rle_dist in &[1usize, 4usize] {
            if pos >= rle_dist && best_len < 258 {
                let max_l = (n - pos).min(258);
                let mut l = 0;
                while l < max_l && data[pos - rle_dist + l] == data[pos + l] {
                    l += 1;
                }
                if l >= 3 && l > best_len {
                    best_len = l;
                    best_dist = rle_dist;
                }
            }
        }

        if best_len >= 3 {
            let (lsym, lextra, lbits) = encode_len(best_len);
            let (lc, ll) = fixed_lit_code(lsym);
            bw.write_huff(lc, ll);
            if lbits > 0 {
                bw.write_bits_lsb(lextra, lbits);
            }
            let (dsym, dextra, dbits) = encode_dist(best_dist);
            bw.write_huff(dsym, 5);
            if dbits > 0 {
                bw.write_bits_lsb(dextra, dbits);
            }
            pos += best_len;
        } else {
            let (c, l) = fixed_lit_code(data[pos] as u16);
            bw.write_huff(c, l);
            pos += 1;
        }
    }

    // End of block (256)
    let (ec, el) = fixed_lit_code(256);
    bw.write_huff(ec, el);
    out.extend_from_slice(&bw.finish());
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

// ============================================================================
// PNG DECODER (8-bit RGB/RGBA/Grayscale, non-interlaced, full RFC 1951 inflate)
// ============================================================================

pub fn decode_png(bytes: &[u8]) -> Result<RgbaImage, String> {
    if bytes.len() < 8 || bytes[0..8] != PNG_SIG {
        return Err("invalid PNG signature (only PNG files are supported; convert JPEG to PNG first)".to_string());
    }

    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut saw_ihdr = false;
    let mut idat = Vec::new();

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        if pos + 12 + len > bytes.len() {
            return Err("truncated PNG chunk".to_string());
        }
        let data = &bytes[pos + 8..pos + 8 + len];
        pos += 12 + len;

        match kind {
            b"IHDR" => {
                if len != 13 {
                    return Err("invalid IHDR chunk length".to_string());
                }
                width = u32::from_be_bytes(data[0..4].try_into().unwrap());
                height = u32::from_be_bytes(data[4..8].try_into().unwrap());
                bit_depth = data[8];
                color_type = data[9];
                interlace = data[12];
                saw_ihdr = true;
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
    }

    if !saw_ihdr || width == 0 || height == 0 {
        return Err("missing or empty PNG IHDR".to_string());
    }
    if bit_depth != 8 {
        return Err(format!(
            "unsupported PNG bit depth {bit_depth} (only 8-bit PNGs are supported)"
        ));
    }
    if interlace != 0 {
        return Err("interlaced PNGs are not supported; re-save as non-interlaced 8-bit PNG".to_string());
    }
    let bpp: usize = match color_type {
        0 => 1, // Grayscale
        2 => 3, // RGB
        4 => 2, // Grayscale + Alpha
        6 => 4, // RGBA
        other => {
            return Err(format!(
                "unsupported PNG color type {other} (supported: 8-bit RGB, RGBA, Grayscale; convert indexed PNG to RGBA)"
            ));
        }
    };

    let raw = zlib_decompress(&idat)?;
    let stride = (width as usize) * bpp;
    let expected = (stride + 1) * (height as usize);
    if raw.len() < expected {
        return Err(format!(
            "decompressed PNG data too short ({} < {})",
            raw.len(),
            expected
        ));
    }

    // Unfilter scanlines
    let mut prev_row = vec![0u8; stride];
    let mut cur_row = vec![0u8; stride];
    let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];

    for y in 0..height as usize {
        let base = y * (stride + 1);
        let filter = raw[base];
        let src = &raw[base + 1..base + 1 + stride];
        for i in 0..stride {
            let a = if i >= bpp { cur_row[i - bpp] } else { 0 };
            let b = prev_row[i];
            let c = if i >= bpp { prev_row[i - bpp] } else { 0 };
            cur_row[i] = match filter {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(b),
                3 => src[i].wrapping_add((((a as u16) + (b as u16)) >> 1) as u8),
                4 => src[i].wrapping_add(paeth(a, b, c)),
                other => return Err(format!("invalid PNG filter byte {other} at row {y}")),
            };
        }

        let dst_row = &mut pixels[y * (width as usize) * 4..(y + 1) * (width as usize) * 4];
        for x in 0..width as usize {
            let di = x * 4;
            let si = x * bpp;
            match color_type {
                0 => {
                    let g = cur_row[si];
                    dst_row[di..di + 4].copy_from_slice(&[g, g, g, 255]);
                }
                2 => {
                    dst_row[di..di + 4]
                        .copy_from_slice(&[cur_row[si], cur_row[si + 1], cur_row[si + 2], 255]);
                }
                4 => {
                    let g = cur_row[si];
                    dst_row[di..di + 4].copy_from_slice(&[g, g, g, cur_row[si + 1]]);
                }
                6 => {
                    dst_row[di..di + 4].copy_from_slice(&cur_row[si..si + 4]);
                }
                _ => unreachable!(),
            }
        }
        prev_row.copy_from_slice(&cur_row);
    }

    Ok(RgbaImage {
        width,
        height,
        pixels,
    })
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let ia = a as i32;
    let ib = b as i32;
    let ic = c as i32;
    let p = ia + ib - ic;
    let pa = (p - ia).abs();
    let pb = (p - ib).abs();
    let pc = (p - ic).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    cur: u64,
    bits: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            cur: 0,
            bits: 0,
        }
    }

    fn ensure(&mut self, n: u32) -> Result<(), String> {
        while self.bits < n {
            if self.byte_pos >= self.data.len() {
                return Err("unexpected EOF in DEFLATE stream".to_string());
            }
            self.cur |= (self.data[self.byte_pos] as u64) << self.bits;
            self.byte_pos += 1;
            self.bits += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n)?;
        let val = (self.cur & ((1u64 << n) - 1)) as u32;
        self.cur >>= n;
        self.bits -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let drop = self.bits % 8;
        self.cur >>= drop;
        self.bits -= drop;
    }

    fn read_u16_le(&mut self) -> Result<u16, String> {
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }
}

struct HuffTable {
    max_bits: u32,
    // Map `(code_len, code)` -> symbol via canonical counts + offsets
    counts: [u16; 16],
    first_code: [u32; 16],
    first_sym: [usize; 16],
    syms: Vec<u16>,
}

impl HuffTable {
    fn from_lengths(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        let mut max_bits = 0u32;
        for &l in lengths {
            if l > 15 {
                return Err("Huffman code length > 15".to_string());
            }
            if l > 0 {
                counts[l as usize] += 1;
                max_bits = max_bits.max(l as u32);
            }
        }
        let mut first_code = [0u32; 16];
        let mut first_sym = [0usize; 16];
        let mut code = 0u32;
        let mut total = 0usize;
        for bits in 1..=15 {
            code <<= 1;
            first_code[bits] = code;
            first_sym[bits] = total;
            code += counts[bits] as u32;
            total += counts[bits] as usize;
        }
        let mut syms = vec![0u16; total];
        let mut offs = first_sym;
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 {
                let b = l as usize;
                syms[offs[b]] = sym as u16;
                offs[b] += 1;
            }
        }
        Ok(Self {
            max_bits,
            counts,
            first_code,
            first_sym,
            syms,
        })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, String> {
        let mut code = 0u32;
        for len in 1..=self.max_bits as usize {
            code = (code << 1) | br.read_bits(1)?;
            let count = self.counts[len] as u32;
            if count > 0 && code >= self.first_code[len] && code - self.first_code[len] < count {
                let idx = self.first_sym[len] + (code - self.first_code[len]) as usize;
                return Ok(self.syms[idx]);
            }
        }
        Err("invalid Huffman code in DEFLATE stream".to_string())
    }
}

fn zlib_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 6 {
        return Err("truncated zlib stream".to_string());
    }
    let cmf = data[0];
    let flg = data[1];
    if (cmf & 0x0F) != 8 {
        return Err(format!("unsupported zlib compression method {}", cmf & 0x0F));
    }
    if !((cmf as u16) * 256 + (flg as u16)).is_multiple_of(31) {
        return Err("invalid zlib header checksum".to_string());
    }
    let start = if (flg & 0x20) != 0 { 6 } else { 2 };
    let mut br = BitReader::new(&data[start..]);
    let mut out = Vec::new();

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                // Stored block
                br.align_byte();
                let len = br.read_u16_le()? as usize;
                let nlen = br.read_u16_le()? as usize;
                if (len ^ 0xFFFF) != nlen {
                    return Err("corrupt stored DEFLATE block length".to_string());
                }
                for _ in 0..len {
                    out.push(br.read_bits(8)? as u8);
                }
            }
            1 => {
                let mut lit_lens = [0u8; 288];
                lit_lens[..=143].fill(8);
                lit_lens[144..=255].fill(9);
                lit_lens[256..=279].fill(7);
                lit_lens[280..=287].fill(8);
                let dist_lens = [5u8; 32];
                let lit_tbl = HuffTable::from_lengths(&lit_lens)?;
                let dist_tbl = HuffTable::from_lengths(&dist_lens)?;
                decode_huff_block(&mut br, &lit_tbl, &dist_tbl, &mut out)?;
            }
            2 => {
                let hlit = br.read_bits(5)? as usize + 257;
                let hdist = br.read_bits(5)? as usize + 1;
                let hclen = br.read_bits(4)? as usize + 4;
                const CL_ORDER: [usize; 19] = [
                    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
                ];
                let mut cl_lens = [0u8; 19];
                for i in 0..hclen {
                    cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
                }
                let cl_tbl = HuffTable::from_lengths(&cl_lens)?;
                let mut all_lens = Vec::with_capacity(hlit + hdist);
                while all_lens.len() < hlit + hdist {
                    let sym = cl_tbl.decode(&mut br)?;
                    match sym {
                        0..=15 => all_lens.push(sym as u8),
                        16 => {
                            let rep = br.read_bits(2)? as usize + 3;
                            let prev = *all_lens
                                .last()
                                .ok_or_else(|| "repeat code 16 with no previous length".to_string())?;
                            for _ in 0..rep {
                                all_lens.push(prev);
                            }
                        }
                        17 => {
                            let rep = br.read_bits(3)? as usize + 3;
                            all_lens.extend(std::iter::repeat_n(0, rep));
                        }
                        18 => {
                            let rep = br.read_bits(7)? as usize + 11;
                            all_lens.extend(std::iter::repeat_n(0, rep));
                        }
                        _ => return Err("invalid code length symbol".to_string()),
                    }
                }
                if all_lens.len() != hlit + hdist {
                    return Err("code length table overflow".to_string());
                }
                let lit_tbl = HuffTable::from_lengths(&all_lens[..hlit])?;
                let dist_tbl = HuffTable::from_lengths(&all_lens[hlit..])?;
                decode_huff_block(&mut br, &lit_tbl, &dist_tbl, &mut out)?;
            }
            _ => return Err("invalid DEFLATE block type 3".to_string()),
        }
        if bfinal != 0 {
            break;
        }
    }
    Ok(out)
}

fn decode_huff_block(
    br: &mut BitReader<'_>,
    lit_tbl: &HuffTable,
    dist_tbl: &HuffTable,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    loop {
        let sym = lit_tbl.decode(br)?;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            break;
        } else if sym <= 285 {
            let lidx = (sym - 257) as usize;
            let len = LEN_BASE[lidx] as usize + br.read_bits(LEN_EXTRA[lidx] as u32)? as usize;
            let dsym = dist_tbl.decode(br)? as usize;
            if dsym >= 30 {
                return Err("invalid DEFLATE distance symbol".to_string());
            }
            let dist = DIST_BASE[dsym] as usize + br.read_bits(DIST_EXTRA[dsym] as u32)? as usize;
            if dist == 0 || dist > out.len() {
                return Err(format!("invalid LZ77 back-reference distance {dist}"));
            }
            for _ in 0..len {
                let b = out[out.len() - dist];
                out.push(b);
            }
        } else {
            return Err(format!("invalid DEFLATE symbol {sym}"));
        }
    }
    Ok(())
}
