//! Generic content-bbox crop: trim uniform margins on any UI screenshot (browser, native, etc.).

use image::{imageops::FilterType, DynamicImage, GenericImageView};

/// Downscale width used for row/column activity analysis (deterministic).
const ANALYSIS_WIDTH: u32 = 400;
/// Row/column must exceed this fraction of peak activity to count as content.
const ACTIVITY_FRAC_OF_PEAK: f32 = 0.07;
/// Minimum padding as fraction of content span on each side.
const PADDING_FRAC: f32 = 0.015;
const MIN_PADDING_PX: u32 = 6;
/// Skip crop if detected content is tinier than this fraction of full frame.
const MIN_CONTENT_AREA_FRAC: f32 = 0.12;
/// Skip crop if we save less than this fraction of pixels on every side (not worth it).
const MIN_SAVINGS_FRAC: f32 = 0.02;

pub fn content_crop_enabled() -> bool {
    env_flag("SCOPE_MODEL_CROP_CONTENT", true)
}

fn env_flag(name: &str, default_on: bool) -> bool {
    match std::env::var(name) {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        }
        Err(_) => default_on,
    }
}

fn smooth_1d(v: &[f32], radius: usize) -> Vec<f32> {
    if v.is_empty() {
        return vec![];
    }
    let r = radius.max(1);
    v.iter()
        .enumerate()
        .map(|(i, _)| {
            let lo = i.saturating_sub(r);
            let hi = (i + r).min(v.len() - 1);
            let sum: f32 = v[lo..=hi].iter().sum();
            sum / (hi - lo + 1) as f32
        })
        .collect()
}

/// Row/column score = horizontal/vertical edge energy + luminance std-dev (handles text and UI, not only hard edges).
fn row_activity(gray: &image::GrayImage) -> Vec<f32> {
    let (w, h) = gray.dimensions();
    if w == 0 || h == 0 {
        return vec![];
    }
    let mut rows = vec![0.0f32; h as usize];
    for y in 0..h {
        let mut sum = 0.0f32;
        let mut sum_sq = 0.0f32;
        let mut edge = 0.0f32;
        for x in 0..w {
            let p = gray.get_pixel(x, y).0[0] as f32;
            sum += p;
            sum_sq += p * p;
            if x > 0 {
                let prev = gray.get_pixel(x - 1, y).0[0] as f32;
                edge += (p - prev).abs();
            }
        }
        let n = w as f32;
        let mean = sum / n;
        let var = (sum_sq / n - mean * mean).max(0.0);
        let edge_norm = if w > 1 { edge / (w - 1) as f32 } else { 0.0 };
        rows[y as usize] = edge_norm + var.sqrt();
    }
    rows
}

fn col_activity(gray: &image::GrayImage) -> Vec<f32> {
    let (w, h) = gray.dimensions();
    if w == 0 || h == 0 {
        return vec![];
    }
    let mut cols = vec![0.0f32; w as usize];
    for x in 0..w {
        let mut sum = 0.0f32;
        let mut sum_sq = 0.0f32;
        let mut edge = 0.0f32;
        for y in 0..h {
            let p = gray.get_pixel(x, y).0[0] as f32;
            sum += p;
            sum_sq += p * p;
            if y > 0 {
                let prev = gray.get_pixel(x, y - 1).0[0] as f32;
                edge += (p - prev).abs();
            }
        }
        let n = h as f32;
        let mean = sum / n;
        let var = (sum_sq / n - mean * mean).max(0.0);
        let edge_norm = if h > 1 { edge / (h - 1) as f32 } else { 0.0 };
        cols[x as usize] = edge_norm + var.sqrt();
    }
    cols
}

fn span_above_threshold(activity: &[f32]) -> Option<(usize, usize)> {
    if activity.is_empty() {
        return None;
    }
    let peak = activity.iter().cloned().fold(0.0f32, f32::max);
    if peak <= 1e-6 {
        return None;
    }
    let thresh = (peak * ACTIVITY_FRAC_OF_PEAK).max(1.0);
    let mut y0 = None;
    let mut y1 = None;
    for (i, &a) in activity.iter().enumerate() {
        if a >= thresh {
            y0 = Some(i);
            break;
        }
    }
    for (i, &a) in activity.iter().enumerate().rev() {
        if a >= thresh {
            y1 = Some(i);
            break;
        }
    }
    match (y0, y1) {
        (Some(a), Some(b)) if a <= b => Some((a, b)),
        _ => None,
    }
}

/// Detect content rectangle in **original** image coordinates `(x, y, w, h)`.
pub fn detect_content_rect(img: &DynamicImage) -> Option<(u32, u32, u32, u32)> {
    let (orig_w, orig_h) = img.dimensions();
    if orig_w < 32 || orig_h < 32 {
        return None;
    }

    let analysis = if orig_w > ANALYSIS_WIDTH {
        let nh = ((orig_h as f64) * (ANALYSIS_WIDTH as f64) / (orig_w as f64)).round() as u32;
        img.resize_exact(ANALYSIS_WIDTH, nh.max(1), FilterType::Triangle)
    } else {
        img.clone()
    };

    let gray = analysis.to_luma8();
    let rows = smooth_1d(&row_activity(&gray), 2);
    let cols = smooth_1d(&col_activity(&gray), 2);
    let (ay0, ay1) = span_above_threshold(&rows)?;
    let (ax0, ax1) = span_above_threshold(&cols)?;

    let (aw, ah) = gray.dimensions();
    if aw == 0 || ah == 0 {
        return None;
    }

    let scale_x = orig_w as f64 / aw as f64;
    let scale_y = orig_h as f64 / ah as f64;

    let mut x0 = (ax0 as f64 * scale_x).floor() as u32;
    let mut y0 = (ay0 as f64 * scale_y).floor() as u32;
    let mut x1 = ((ax1 + 1) as f64 * scale_x).ceil() as u32;
    let mut y1 = ((ay1 + 1) as f64 * scale_y).ceil() as u32;

    x1 = x1.min(orig_w);
    y1 = y1.min(orig_h);

    let cw = x1.saturating_sub(x0);
    let ch = y1.saturating_sub(y0);
    if cw < 16 || ch < 16 {
        return None;
    }

    let content_area = (cw as f64) * (ch as f64);
    let full_area = (orig_w as f64) * (orig_h as f64);
    if content_area / full_area < MIN_CONTENT_AREA_FRAC as f64 {
        return None;
    }

    let pad_x = ((cw as f64) * PADDING_FRAC as f64)
        .max(MIN_PADDING_PX as f64)
        .round() as u32;
    let pad_y = ((ch as f64) * PADDING_FRAC as f64)
        .max(MIN_PADDING_PX as f64)
        .round() as u32;

    x0 = x0.saturating_sub(pad_x);
    y0 = y0.saturating_sub(pad_y);
    x1 = (x1 + pad_x).min(orig_w);
    y1 = (y1 + pad_y).min(orig_h);

    let cw = x1.saturating_sub(x0);
    let ch = y1.saturating_sub(y0);

    let saved_x = (orig_w - cw) as f64 / orig_w as f64;
    let saved_y = (orig_h - ch) as f64 / orig_h as f64;
    if saved_x < MIN_SAVINGS_FRAC as f64 && saved_y < MIN_SAVINGS_FRAC as f64 {
        return None;
    }

    Some((x0, y0, cw, ch))
}

/// Crop uniform margins when detected; otherwise return a clone of the input.
pub fn crop_to_content(img: DynamicImage) -> DynamicImage {
    if !content_crop_enabled() {
        return img;
    }
    match detect_content_rect(&img) {
        Some((x, y, w, h)) => img.crop_imm(x, y, w, h),
        None => img,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn framed_content(fw: u32, fh: u32, border: u32, outer: u8) -> DynamicImage {
        let mut img = RgbImage::new(fw, fh);
        for y in 0..fh {
            for x in 0..fw {
                let on_border = x < border
                    || y < border
                    || x >= fw - border
                    || y >= fh - border;
                let v = if on_border {
                    outer
                } else {
                    // Simulate document/UI texture (uniform fills alone have no edges).
                    (((x + y) * 17) % 40) as u8 + 60
                };
                img.put_pixel(x, y, Rgb([v, v, v]));
            }
        }
        DynamicImage::ImageRgb8(img)
    }

    #[test]
    fn detects_inner_panel_on_uniform_margins() {
        let img = framed_content(800, 600, 80, 10);
        let (x, y, w, h) = detect_content_rect(&img).expect("content rect");
        assert!(x >= 60 && x <= 100);
        assert!(y >= 60 && y <= 100);
        assert!(w <= 680 && w >= 600);
        assert!(h <= 480 && h >= 400);
    }

    #[test]
    fn full_bleed_noise_skips_crop_when_no_margins() {
        let mut img = RgbImage::new(200, 200);
        for y in 0..200 {
            for x in 0..200 {
                let v = ((x * 17 + y * 31) % 200) as u8 + 20;
                img.put_pixel(x, y, Rgb([v, v / 2, v / 3]));
            }
        }
        let d = DynamicImage::ImageRgb8(img);
        // No uniform margin → crop should not shrink the frame meaningfully.
        assert!(detect_content_rect(&d).is_none());
    }
}
