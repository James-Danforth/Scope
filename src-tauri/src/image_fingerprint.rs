//! Small grayscale thumbnails for deterministic visual compare (scroll EOF, model dedup).

pub const THUMB_W: u32 = 72;
pub const THUMB_H: u32 = 72;

/// 72×72 luminance fingerprint from RGBA (nearest-neighbor downsample).
pub fn rgba_thumb_y_fingerprint(buf: &[u8], w: u32, h: u32) -> Vec<u8> {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || buf.len() < expected {
        return vec![0u8; (THUMB_W * THUMB_H) as usize];
    }
    let mut out = Vec::with_capacity((THUMB_W * THUMB_H) as usize);
    for ty in 0..THUMB_H {
        let sy = ((ty as u64) * (h as u64) / (THUMB_H as u64)) as u32;
        for tx in 0..THUMB_W {
            let sx = ((tx as u64) * (w as u64) / (THUMB_W as u64)) as u32;
            let i = ((sy * w + sx) * 4) as usize;
            let r = buf[i] as u32;
            let g = buf[i + 1] as u32;
            let b = buf[i + 2] as u32;
            let y = ((r * 299 + g * 587 + b * 114) / 1000) as u8;
            out.push(y);
        }
    }
    out
}

/// Fingerprint from any `image` crate RGB view (after crop/resize).
pub fn rgb8_thumb_y_fingerprint(img: &image::RgbImage) -> Vec<u8> {
    let (w, h) = img.dimensions();
    let mut buf = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for y in 0..h {
        for x in 0..w {
            let p = img.get_pixel(x, y);
            buf.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
    }
    rgba_thumb_y_fingerprint(&buf, w, h)
}

/// True when mean absolute difference per thumb pixel ≤ `max_mean_abs_diff`.
pub fn visual_thumb_similar(a: &[u8], b: &[u8], max_mean_abs_diff: f32) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let sum: u64 = a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| x.abs_diff(*y) as u64)
        .sum();
    let mean = sum as f32 / a.len() as f32;
    mean <= max_mean_abs_diff
}
