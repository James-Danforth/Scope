//! Model-only image policy: content crop → dedup → resize → JPEG (OCR keeps full-res PNGs).

use std::fs;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView};
use tauri::AppHandle;

use crate::content_crop::crop_to_content;
use crate::image_fingerprint::{rgb8_thumb_y_fingerprint, visual_thumb_similar};
use crate::CaptureMeta;

use super::types::{ModelImageSlice, PreparedImages};

fn env_u32(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

fn env_u8(name: &str, default: u8) -> u8 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
        .clamp(1, 100)
}

fn env_f32(name: &str, default: f32) -> f32 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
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

/// Longest edge sent to the model (`0` = send original PNG bytes, no resize).
pub fn model_max_edge_px() -> u32 {
    env_u32("SCOPE_MODEL_IMAGE_MAX_EDGE", 1280)
}

fn model_jpeg_quality() -> u8 {
    env_u8("SCOPE_MODEL_JPEG_QUALITY", 85)
}

fn model_dedup_enabled() -> bool {
    env_flag("SCOPE_MODEL_DEDUP", true)
}

fn model_dedup_mean_diff() -> f32 {
    env_f32("SCOPE_MODEL_DEDUP_MEAN_DIFF", 4.25).max(0.5)
}

fn model_prepared_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = crate::scope_dir(app)?.join("captures").join("model-prepared");
    fs::create_dir_all(&dir).map_err(|e| format!("create model-prepared dir: {e}"))?;
    Ok(dir)
}

fn scaled_dimensions(w: u32, h: u32, max_edge: u32) -> (u32, u32) {
    if max_edge == 0 {
        return (w, h);
    }
    let (lw, lh) = (w.max(1), h.max(1));
    if lw.max(lh) <= max_edge {
        return (lw, lh);
    }
    let scale = if lw >= lh {
        max_edge as f64 / lw as f64
    } else {
        max_edge as f64 / lh as f64
    };
    let nw = ((lw as f64) * scale).round() as u32;
    let nh = ((lh as f64) * scale).round() as u32;
    (nw.max(1), nh.max(1))
}

fn write_jpeg(img: &DynamicImage, path: &Path, quality: u8) -> Result<(), String> {
    let rgb = img.to_rgb8();
    let mut buf = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut buf, quality);
    enc.encode(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .map_err(|e| format!("jpeg encode: {e}"))?;
    fs::write(path, buf).map_err(|e| format!("write {}: {e}", path.display()))
}

struct ProcessedFrame {
    image: DynamicImage,
    thumb: Vec<u8>,
}

fn load_process_frame(src: &Path) -> Result<ProcessedFrame, String> {
    let img = image::open(src).map_err(|e| format!("open {}: {e}", src.display()))?;
    let cropped = crop_to_content(img);
    let rgb = cropped.to_rgb8();
    let thumb = rgb8_thumb_y_fingerprint(&rgb);
    Ok(ProcessedFrame {
        image: DynamicImage::ImageRgb8(rgb),
        thumb,
    })
}

fn encode_model_jpeg(
    img: &DynamicImage,
    out_path: &Path,
    max_edge: u32,
    quality: u8,
) -> Result<ModelImageSlice, String> {
    if max_edge == 0 {
        let out_png = out_path.with_extension("png");
        let rgb = img.to_rgb8();
        image::DynamicImage::ImageRgb8(rgb)
            .save_with_format(&out_png, image::ImageFormat::Png)
            .map_err(|e| format!("write png: {e}"))?;
        return Ok(ModelImageSlice { path: out_png });
    }

    let (sw, sh) = img.dimensions();
    let (dw, dh) = scaled_dimensions(sw, sh, max_edge);
    let out_img = if dw != sw || dh != sh {
        img.resize_exact(dw, dh, FilterType::Triangle)
    } else {
        img.clone()
    };

    let out_jpg = out_path.with_extension("jpg");
    write_jpeg(&out_img, &out_jpg, quality)?;
    Ok(ModelImageSlice { path: out_jpg })
}

/// Build model-facing images; retain original paths for OCR.
pub fn preprocess_images(
    app: &AppHandle,
    macro_id: &str,
    ocr_slices: &[(PathBuf, CaptureMeta)],
) -> Result<PreparedImages, String> {
    let max_edge = model_max_edge_px();
    let quality = model_jpeg_quality();
    let dedup = model_dedup_enabled();
    let dedup_thresh = model_dedup_mean_diff();
    let dir = model_prepared_dir(app)?;

    let mut model_slices = Vec::new();
    let mut temp_paths = Vec::new();
    let mut attached_capture_indices = Vec::new();
    let mut prev_thumb: Option<Vec<u8>> = None;
    let total = ocr_slices.len();

    for (i, (src, _meta)) in ocr_slices.iter().enumerate() {
        let frame = load_process_frame(src)?;

        if dedup {
            if let Some(ref prev) = prev_thumb {
                if visual_thumb_similar(prev, &frame.thumb, dedup_thresh) {
                    eprintln!(
                        "scope[image]: skip model attachment for capture slice {i}/{last} (near-duplicate of slice {})",
                        i.saturating_sub(1),
                        last = total.saturating_sub(1)
                    );
                    continue;
                }
            }
        }
        prev_thumb = Some(frame.thumb);

        let stem = format!(
            "slice-{:03}-{}",
            attached_capture_indices.len(),
            macro_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .take(32)
                .collect::<String>()
        );
        let out_base = dir.join(stem);
        let model = encode_model_jpeg(&frame.image, &out_base, max_edge, quality)?;
        temp_paths.push(model.path.clone());
        attached_capture_indices.push(i as u32);
        model_slices.push(model);
    }

    if model_slices.is_empty() {
        // All slices deduped — always send at least the first capture.
        let frame = load_process_frame(&ocr_slices[0].0)?;
        let out_base = dir.join(format!(
            "slice-000-{}",
            macro_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .take(32)
                .collect::<String>()
        ));
        let model = encode_model_jpeg(&frame.image, &out_base, max_edge, quality)?;
        temp_paths.push(model.path.clone());
        attached_capture_indices.push(0);
        model_slices.push(model);
        eprintln!("scope[image]: all slices deduped; re-attaching capture slice 0 only");
    }

    if attached_capture_indices.len() < total {
        eprintln!(
            "scope[image]: model attachments {}/{} capture slices (crop max_edge={max_edge}px dedup={dedup})",
            attached_capture_indices.len(),
            total
        );
    }

    Ok(PreparedImages {
        model_slices,
        temp_paths,
        attached_capture_indices,
        total_capture_slices: total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_dimensions_caps_long_edge() {
        assert_eq!(scaled_dimensions(1920, 1080, 1280), (1280, 720));
        assert_eq!(scaled_dimensions(800, 600, 1280), (800, 600));
    }
}
