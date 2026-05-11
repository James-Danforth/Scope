//! Map model-provided **text anchors** to pixel boxes using Windows **OCR** (same pixel space as our PNG).

use std::path::Path;

use crate::{ModelBox, ModelTextAnchor};

#[cfg(windows)]
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(windows)]
fn rect_to_box(
    anchor: &ModelTextAnchor,
    r: windows::Foundation::Rect,
    iw: u32,
    ih: u32,
    pad_x: i32,
    pad_y: i32,
) -> Option<ModelBox> {
    let x0 = r.X.floor() as i32;
    let y0 = r.Y.floor() as i32;
    let w0 = r.Width.ceil() as i32;
    let h0 = r.Height.ceil() as i32;
    let x = (x0.saturating_sub(pad_x)).clamp(0, iw.saturating_sub(1) as i32) as u32;
    let y = (y0.saturating_sub(pad_y)).clamp(0, ih.saturating_sub(1) as i32) as u32;
    let w = (w0.saturating_add(pad_x * 2))
        .clamp(1, (iw as i32).saturating_sub(x as i32)) as u32;
    let h = (h0.saturating_add(pad_y * 2))
        .clamp(1, (ih as i32).saturating_sub(y as i32)) as u32;
    Some(ModelBox {
        label: anchor.label.clone(),
        x,
        y,
        w,
        h,
        slice_index: 0,
        recommendation: anchor.recommendation.clone(),
        find: anchor.find.clone(),
        replace: anchor.replace.clone(),
    })
}

#[cfg(windows)]
fn union_rect(a: windows::Foundation::Rect, b: windows::Foundation::Rect) -> windows::Foundation::Rect {
    let ax2 = a.X + a.Width;
    let ay2 = a.Y + a.Height;
    let bx2 = b.X + b.Width;
    let by2 = b.Y + b.Height;
    let x1 = a.X.min(b.X);
    let y1 = a.Y.min(b.Y);
    let x2 = ax2.max(bx2);
    let y2 = ay2.max(by2);
    windows::Foundation::Rect {
        X: x1,
        Y: y1,
        Width: x2 - x1,
        Height: y2 - y1,
    }
}

#[cfg(windows)]
fn union_line_words(line: &windows::Media::Ocr::OcrLine) -> Option<windows::Foundation::Rect> {
    let words = line.Words().ok()?;
    let n = words.Size().ok()?;
    if n == 0 {
        return None;
    }
    let mut u = words.GetAt(0).ok()?.BoundingRect().ok()?;
    for i in 1..n {
        let r = words.GetAt(i).ok()?.BoundingRect().ok()?;
        u = union_rect(u, r);
    }
    Some(u)
}

/// Run Windows.Media.Ocr on the PNG and outline each anchor (`text`) by matching OCR lines / words.
#[cfg(windows)]
pub fn boxes_from_anchors_png(
    png_path: &Path,
    image_width: u32,
    image_height: u32,
    anchors: &[ModelTextAnchor],
) -> Result<Vec<ModelBox>, String> {
    use std::fs;
    use windows::{
        Graphics::Imaging::BitmapDecoder,
        Media::Ocr::OcrEngine,
        Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
        Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    };

    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    struct RoGuard;
    impl Drop for RoGuard {
        fn drop(&mut self) {
            unsafe {
                RoUninitialize();
            }
        }
    }
    let _ro = RoGuard;

    if anchors.is_empty() {
        return Ok(Vec::new());
    }

    let bytes = fs::read(png_path).map_err(|e| format!("read png: {e}"))?;

    let stream = InMemoryRandomAccessStream::new().map_err(|e| format!("stream: {e:?}"))?;
    let writer =
        DataWriter::CreateDataWriter(&stream).map_err(|e| format!("DataWriter::new: {e:?}"))?;
    writer.WriteBytes(&bytes).map_err(|e| format!("WriteBytes: {e:?}"))?;
    writer
        .StoreAsync()
        .map_err(|e| format!("StoreAsync start: {e:?}"))?
        .get()
        .map_err(|e| format!("StoreAsync: {e:?}"))?;
    let _ = writer.DetachStream();
    stream
        .Seek(0)
        .map_err(|e| format!("Seek: {e:?}"))?;

    let decoder = BitmapDecoder::CreateAsync(&stream)
        .map_err(|e| format!("CreateAsync start: {e:?}"))?
        .get()
        .map_err(|e| format!("decoder create: {e:?}"))?;
    let bitmap = decoder
        .GetSoftwareBitmapAsync()
        .map_err(|e| format!("GetSoftwareBitmapAsync start: {e:?}"))?
        .get()
        .map_err(|e| format!("GetSoftwareBitmap: {e:?}"))?;

    let engine =
        OcrEngine::TryCreateFromUserProfileLanguages().map_err(|e| format!("OcrEngine: {e:?}"))?;
    let ocr_result = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| format!("RecognizeAsync start: {e:?}"))?
        .get()
        .map_err(|e| format!("recognize: {e:?}"))?;

    let lines = ocr_result.Lines().map_err(|e| format!("Lines: {e:?}"))?;
    let n_lines = lines.Size().map_err(|e| format!("lines Size: {e:?}"))?;

    let mut out = Vec::new();

    'anchor_loop: for a in anchors {
        let needle = norm(a.text.trim());
        if needle.is_empty() {
            continue;
        }

        let mut best: Option<(i32, windows::Foundation::Rect)> = None;

        for i in 0..n_lines {
            let line = lines.GetAt(i).map_err(|e| format!("GetAt line: {e:?}"))?;
            let hay = norm(
                &line
                    .Text()
                    .map_err(|e| format!("line Text: {e:?}"))?
                    .to_string(),
            );
            if !hay.contains(&needle) {
                continue;
            }
            if let Some(r) = union_line_words(&line) {
                let score = hay.len() as i32 - needle.len() as i32;
                match best {
                    None => best = Some((score, r)),
                    Some((s0, _)) if score < s0 => best = Some((score, r)),
                    _ => {}
                }
            }
        }

        if let Some((_, r)) = best {
            if let Some(b) = rect_to_box(a, r, image_width, image_height, 8, 2) {
                out.push(b);
                continue 'anchor_loop;
            }
        }

        for i in 0..n_lines {
            let line = lines
                .GetAt(i)
                .map_err(|e| format!("GetAt line (words): {e:?}"))?;
            let words = line.Words().map_err(|e| format!("Words: {e:?}"))?;
            let nw = words.Size().map_err(|e| format!("Words Size: {e:?}"))?;
            for wi in 0..nw {
                let w = words
                    .GetAt(wi)
                    .map_err(|e| format!("GetAt word: {e:?}"))?;
                let wt = norm(&w.Text().map_err(|e| format!("word Text: {e:?}"))?.to_string());
                if wt.contains(&needle) || needle.contains(&wt) || wt.starts_with(&needle) {
                    let r = w
                        .BoundingRect()
                        .map_err(|e| format!("BoundingRect: {e:?}"))?;
                    if let Some(b) = rect_to_box(a, r, image_width, image_height, 8, 2) {
                        out.push(b);
                        continue 'anchor_loop;
                    }
                }
            }
        }

        eprintln!(
            "scope: anchor not found via OCR label={:?} text={:?}",
            a.label, a.text
        );
    }

    Ok(out)
}

#[cfg(not(windows))]
pub fn boxes_from_anchors_png(
    _png_path: &Path,
    _image_width: u32,
    _image_height: u32,
    _anchors: &[ModelTextAnchor],
) -> Result<Vec<ModelBox>, String> {
    Err("text anchors require Windows OCR".into())
}
