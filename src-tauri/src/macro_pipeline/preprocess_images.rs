//! Deterministic downscale/re-encode for vision API (OCR keeps full-res captures).

use std::fs;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::GenericImageView;
use tauri::AppHandle;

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

/// Longest edge sent to the model (`0` = send original PNG bytes, no resize).
pub fn model_max_edge_px() -> u32 {
    env_u32("SCOPE_MODEL_IMAGE_MAX_EDGE", 1280)
}

fn model_jpeg_quality() -> u8 {
    env_u8("SCOPE_MODEL_JPEG_QUALITY", 85)
}

fn model_prepared_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = crate::scope_dir(app)?.join("captures").join("model-prepared");
    fs::create_dir_all(&dir).map_err(|e| format!("create model-prepared dir: {e}"))?;
    Ok(dir)
}

/// Deterministic scale: integer output dimensions from max edge cap.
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

fn write_jpeg(img: &image::DynamicImage, path: &Path, quality: u8) -> Result<(), String> {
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

fn prepare_one_slice(
    src: &Path,
    out_path: &Path,
    max_edge: u32,
    jpeg_quality: u8,
) -> Result<ModelImageSlice, String> {
    if max_edge == 0 {
        let out_png = out_path.with_extension("png");
        fs::copy(src, &out_png)
            .map_err(|e| format!("copy {} → {}: {e}", src.display(), out_png.display()))?;
        return Ok(ModelImageSlice { path: out_png });
    }

    let img = image::open(src).map_err(|e| format!("open {}: {e}", src.display()))?;
    let (sw, sh) = img.dimensions();
    let (dw, dh) = scaled_dimensions(sw, sh, max_edge);
    let out_img = if dw != sw || dh != sh {
        img.resize_exact(dw, dh, FilterType::Triangle)
    } else {
        img
    };

    let out_jpg = out_path.with_extension("jpg");
    write_jpeg(&out_img, &out_jpg, jpeg_quality)?;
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
    let dir = model_prepared_dir(app)?;

    let mut model_slices = Vec::with_capacity(ocr_slices.len());
    let mut temp_paths = Vec::with_capacity(ocr_slices.len());

    for (i, (src, _meta)) in ocr_slices.iter().enumerate() {
        let stem = format!(
            "slice-{:03}-{}",
            i,
            macro_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .take(32)
                .collect::<String>()
        );
        let out_base = dir.join(stem);
        let model = prepare_one_slice(src, &out_base, max_edge, quality)?;
        temp_paths.push(model.path.clone());
        model_slices.push(model);
    }

    Ok(PreparedImages {
        model_slices,
        temp_paths,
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

    #[test]
    fn scaled_dimensions_zero_means_no_cap() {
        assert_eq!(scaled_dimensions(4000, 3000, 0), (4000, 3000));
    }
}
