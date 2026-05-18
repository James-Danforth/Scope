//! Map model-provided **text anchors** to pixel boxes using Windows **OCR** (same pixel space as our PNG).

use std::path::Path;

use crate::{ModelBox, ModelTextAnchor};

/// Options for [`boxes_from_anchors_png`].
#[derive(Clone, Copy, Debug, Default)]
pub struct BoxesFromAnchorsOpts {
    /// When false, per-anchor "not found" lines are suppressed (used while probing scroll slices
    /// for a single anchor — otherwise the same miss is logged once per slice).
    pub log_misses: bool,
}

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

/// Fold Unicode for robust substring match between **model text** and **Windows OCR** output.
/// Handles smart quotes vs ASCII, combining accents (`Salté` vs `Salte`), NBSP, etc., and common
/// cases where OCR splits `C++` into `c + +`.
#[cfg(windows)]
fn fold_for_ocr(s: &str) -> String {
    use unicode_normalization::char::is_combining_mark;
    use unicode_normalization::UnicodeNormalization;

    let decomposed: String = s
        .chars()
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect();
    let mut out = String::with_capacity(decomposed.len());
    for c in decomposed.chars() {
        out.push(match c {
            '\u{2018}' | '\u{2019}' | '\u{02BC}' | '\u{02BB}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{00A0}' | '\u{202F}' => ' ',
            '？' => '?',
            '！' => '!',
            _ => c,
        });
    }
    // OCR often reads "C++" as separate tokens; collapse after spaces are normalized.
    let mut t = out;
    for _ in 0..8 {
        let before = t.clone();
        t = t
            .replace("c + +", "c++")
            .replace("c ++", "c++")
            .replace("c+ +", "c++")
            .replace("f + +", "f++")
            .replace("f ++", "f++");
        if t == before {
            break;
        }
    }
    t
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
    let w = (w0.saturating_add(pad_x * 2)).clamp(1, (iw as i32).saturating_sub(x as i32)) as u32;
    let h = (h0.saturating_add(pad_y * 2)).clamp(1, (ih as i32).saturating_sub(y as i32)) as u32;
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
fn union_rect(
    a: windows::Foundation::Rect,
    b: windows::Foundation::Rect,
) -> windows::Foundation::Rect {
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

/// Tight rect around OCR words whose folded text, space-joined, contains `needle_fold` (or
/// `find_fold` if longer and present). Falls back to full-line union.
#[cfg(windows)]
fn needle_rect_in_line(
    line: &windows::Media::Ocr::OcrLine,
    needle_fold: &str,
    find_fold: &str,
) -> Option<windows::Foundation::Rect> {
    let words = line.Words().ok()?;
    let n = words.Size().ok()?;
    if n == 0 {
        return union_line_words(line);
    }

    let mut pieces: Vec<(String, windows::Foundation::Rect)> = Vec::with_capacity(n as usize);
    for i in 0..n {
        let w = words.GetAt(i).ok()?;
        let wt = norm(&w.Text().ok()?.to_string());
        let wf = fold_for_ocr(&wt);
        let r = w.BoundingRect().ok()?;
        pieces.push((wf, r));
    }

    let mut concat = String::new();
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(pieces.len());
    for (wf, _) in &pieces {
        let start = concat.len();
        if !concat.is_empty() {
            concat.push(' ');
        }
        concat.push_str(wf);
        spans.push((start, concat.len()));
    }

    let union_all = || -> Option<windows::Foundation::Rect> {
        let mut u = pieces.first()?.1;
        for (_, r) in pieces.iter().skip(1) {
            u = union_rect(u, *r);
        }
        Some(u)
    };

    let try_sub = |sub: &str| -> Option<windows::Foundation::Rect> {
        if sub.is_empty() {
            return None;
        }
        let idx = concat.find(sub)?;
        let end = idx + sub.len();
        let mut acc: Option<windows::Foundation::Rect> = None;
        for (wi, (ws, we)) in spans.iter().enumerate() {
            if *we <= idx || *ws >= end {
                continue;
            }
            let r = pieces[wi].1;
            acc = Some(match acc {
                None => r,
                Some(a) => union_rect(a, r),
            });
        }
        acc
    };

    try_sub(needle_fold)
        .or_else(|| {
            try_sub(find_fold).filter(|_| !find_fold.is_empty() && find_fold != needle_fold)
        })
        .or_else(union_all)
}

#[cfg(windows)]
struct AnchorPrep {
    needle_fold: String,
    pre_fold: String,
    post_fold: String,
}

#[cfg(windows)]
fn prep_anchor(a: &ModelTextAnchor) -> Option<AnchorPrep> {
    let needle_fold = fold_for_ocr(&norm(a.text.trim()));
    if needle_fold.is_empty() {
        return None;
    }
    let find_fold = fold_for_ocr(&norm(a.find.trim()));
    let (pre, post) = if find_fold.is_empty() {
        (String::new(), String::new())
    } else if let Some(idx) = find_fold.find(&needle_fold) {
        (
            find_fold[..idx].trim().to_string(),
            find_fold[idx + needle_fold.len()..].trim().to_string(),
        )
    } else {
        (String::new(), String::new())
    };
    Some(AnchorPrep {
        needle_fold,
        pre_fold: pre,
        post_fold: post,
    })
}

#[cfg(windows)]
fn longest_common_suffix_bytes(a: &str, b: &str) -> usize {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let n = ab.len().min(bb.len());
    let mut count = 0;
    for i in 1..=n {
        if ab[ab.len() - i] == bb[bb.len() - i] {
            count += 1;
        } else {
            break;
        }
    }
    count
}

#[cfg(windows)]
fn longest_common_prefix_bytes(a: &str, b: &str) -> usize {
    a.as_bytes()
        .iter()
        .zip(b.as_bytes().iter())
        .take_while(|(x, y)| x == y)
        .count()
}

#[cfg(windows)]
fn anchor_text_present_in_ocr(ocr: &PngOcr, anchor: &ModelTextAnchor) -> bool {
    let Some(prep) = prep_anchor(anchor) else {
        return false;
    };
    for slot in &ocr.line_folds {
        let Some(line_fold) = slot else {
            continue;
        };
        if score_line_match(line_fold, &prep).is_some() {
            return true;
        }
    }
    if prep.needle_fold.contains(' ') {
        return false;
    }
    let lines = match ocr.result.Lines() {
        Ok(l) => l,
        Err(_) => return false,
    };
    let n_lines = match lines.Size() {
        Ok(n) => n,
        Err(_) => return false,
    };
    for li in 0..n_lines {
        let Ok(line) = lines.GetAt(li) else {
            continue;
        };
        let Ok(words) = line.Words() else {
            continue;
        };
        let Ok(nw) = words.Size() else {
            continue;
        };
        for wi in 0..nw {
            let Ok(w) = words.GetAt(wi) else {
                continue;
            };
            let Ok(t) = w.Text() else {
                continue;
            };
            let wt = fold_for_ocr(&norm(&t.to_string()));
            if wt.contains(&prep.needle_fold) {
                return true;
            }
        }
    }
    false
}

#[cfg(windows)]
struct PngOcr {
    result: windows::Media::Ocr::OcrResult,
    line_folds: Vec<Option<String>>,
}

#[cfg(windows)]
fn recognize_png_ocr(png_path: &Path) -> Result<PngOcr, String> {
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

    let bytes = fs::read(png_path).map_err(|e| format!("read png: {e}"))?;
    let stream = InMemoryRandomAccessStream::new().map_err(|e| format!("stream: {e:?}"))?;
    let writer =
        DataWriter::CreateDataWriter(&stream).map_err(|e| format!("DataWriter::new: {e:?}"))?;
    writer
        .WriteBytes(&bytes)
        .map_err(|e| format!("WriteBytes: {e:?}"))?;
    writer
        .StoreAsync()
        .map_err(|e| format!("StoreAsync start: {e:?}"))?
        .get()
        .map_err(|e| format!("StoreAsync: {e:?}"))?;
    let _ = writer.DetachStream();
    stream.Seek(0).map_err(|e| format!("Seek: {e:?}"))?;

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
    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| format!("RecognizeAsync start: {e:?}"))?
        .get()
        .map_err(|e| format!("recognize: {e:?}"))?;

    let lines = result.Lines().map_err(|e| format!("Lines: {e:?}"))?;
    let n_lines = lines.Size().map_err(|e| format!("lines Size: {e:?}"))?;
    let mut line_folds = Vec::with_capacity(n_lines as usize);
    for li in 0..n_lines {
        let line = lines.GetAt(li).map_err(|e| format!("GetAt line: {e:?}"))?;
        let text = line
            .Text()
            .map_err(|e| format!("line Text: {e:?}"))?
            .to_string();
        let folded = fold_for_ocr(&norm(&text));
        line_folds.push(if folded.is_empty() {
            None
        } else {
            Some(folded)
        });
    }

    Ok(PngOcr {
        result,
        line_folds,
    })
}

/// Keep only anchors whose `text` (or `find`) appears in the **capture** via OCR — not in `summary`.
///
/// The model's job is to *name* text that was already on screen before the API call; we verify that here.
#[cfg(windows)]
pub fn retain_anchors_visible_on_slices(
    slices: &[(std::path::PathBuf, crate::CaptureMeta)],
    anchors: &mut Vec<ModelTextAnchor>,
) {
    if anchors.is_empty() || slices.is_empty() {
        return;
    }

    let mut ocr_cache: Vec<Option<PngOcr>> = Vec::with_capacity(slices.len());
    for (path, _) in slices {
        ocr_cache.push(recognize_png_ocr(path).ok());
    }

    let before = anchors.len();
    anchors.retain(|a| {
        let probe = if !a.text.trim().is_empty() {
            a
        } else if !a.find.trim().is_empty() {
            &ModelTextAnchor {
                text: a.find.clone(),
                ..a.clone()
            }
        } else {
            return false;
        };

        let hinted = probe.slice_index as usize;
        let mut order: Vec<usize> = Vec::with_capacity(slices.len());
        if hinted < slices.len() {
            order.push(hinted);
        }
        for i in 0..slices.len() {
            if !order.contains(&i) {
                order.push(i);
            }
        }

        for si in order {
            let Some(ocr) = ocr_cache.get(si).and_then(|c| c.as_ref()) else {
                continue;
            };
            if anchor_text_present_in_ocr(ocr, probe) {
                return true;
            }
        }

        let snippet: String = probe.text.chars().take(56).collect();
        let suffix = if probe.text.chars().count() > 56 { "…" } else { "" };
        eprintln!(
            "scope: dropping anchor {:?} — {:?}{} not found on capture (must be visible screen text, not summary/response prose)",
            a.label,
            snippet,
            suffix
        );
        false
    });

    if before > anchors.len() {
        eprintln!(
            "scope: kept {} of {} anchor(s) after OCR screen check",
            anchors.len(),
            before
        );
    }
}

#[cfg(not(windows))]
pub fn retain_anchors_visible_on_slices(
    _slices: &[(std::path::PathBuf, crate::CaptureMeta)],
    _anchors: &mut Vec<ModelTextAnchor>,
) {
}

#[cfg(windows)]
fn score_line_match(line_fold: &str, prep: &AnchorPrep) -> Option<i64> {
    let idx = line_fold.find(&prep.needle_fold)?;
    let line_pre = &line_fold[..idx];
    let line_post = &line_fold[idx + prep.needle_fold.len()..];

    let mut score: i64 = 1_000;
    if !prep.pre_fold.is_empty() {
        score += longest_common_suffix_bytes(&prep.pre_fold, line_pre) as i64 * 10;
    }
    if !prep.post_fold.is_empty() {
        score += longest_common_prefix_bytes(&prep.post_fold, line_post) as i64 * 10;
    }
    score -= (line_fold.len() as i64).saturating_sub(prep.needle_fold.len() as i64) / 8;
    Some(score)
}

#[cfg(windows)]
pub fn boxes_from_anchors_png(
    png_path: &Path,
    image_width: u32,
    image_height: u32,
    anchors: &[ModelTextAnchor],
    opts: BoxesFromAnchorsOpts,
) -> Result<Vec<Option<ModelBox>>, String> {
    use std::collections::HashSet;

    let mut out: Vec<Option<ModelBox>> = vec![None; anchors.len()];
    if anchors.is_empty() {
        return Ok(out);
    }

    let ocr = recognize_png_ocr(png_path)?;
    let lines = ocr.result.Lines().map_err(|e| format!("Lines: {e:?}"))?;
    let n_lines = lines.Size().map_err(|e| format!("lines Size: {e:?}"))?;
    let line_fold_cache = &ocr.line_folds;

    let preps: Vec<Option<AnchorPrep>> = anchors.iter().map(prep_anchor).collect();
    let mut claimed_lines: HashSet<usize> = HashSet::new();

    for (ai, prep_opt) in preps.iter().enumerate() {
        let Some(prep) = prep_opt else {
            continue;
        };
        let find_fold = fold_for_ocr(&norm(anchors[ai].find.trim()));
        let mut best: Option<(i64, usize)> = None;
        for (li, slot) in line_fold_cache.iter().enumerate() {
            if claimed_lines.contains(&li) {
                continue;
            }
            let Some(line_fold) = slot else {
                continue;
            };
            let Some(score) = score_line_match(line_fold, prep) else {
                continue;
            };
            match best {
                None => best = Some((score, li)),
                Some((s0, _)) if score > s0 => best = Some((score, li)),
                _ => {}
            }
        }
        if let Some((_, li)) = best {
            claimed_lines.insert(li);
            let line = lines
                .GetAt(li as u32)
                .map_err(|e| format!("GetAt winning line: {e:?}"))?;
            let rect = needle_rect_in_line(&line, &prep.needle_fold, &find_fold);
            if let Some(rect) = rect {
                if let Some(b) = rect_to_box(&anchors[ai], rect, image_width, image_height, 8, 2) {
                    out[ai] = Some(b);
                }
            }
        }
    }

    for (ai, prep_opt) in preps.iter().enumerate() {
        if out[ai].is_some() {
            continue;
        }
        let Some(prep) = prep_opt else {
            continue;
        };
        if prep.needle_fold.contains(' ') {
            continue;
        }

        'word_loop: for li in 0..n_lines {
            let line = lines
                .GetAt(li)
                .map_err(|e| format!("GetAt line (words): {e:?}"))?;
            let words = line.Words().map_err(|e| format!("Words: {e:?}"))?;
            let nw = words.Size().map_err(|e| format!("Words Size: {e:?}"))?;
            for wi in 0..nw {
                let w = words.GetAt(wi).map_err(|e| format!("GetAt word: {e:?}"))?;
                let wt = fold_for_ocr(&norm(
                    &w.Text()
                        .map_err(|e| format!("word Text: {e:?}"))?
                        .to_string(),
                ));
                if wt.contains(&prep.needle_fold) {
                    let r = w
                        .BoundingRect()
                        .map_err(|e| format!("BoundingRect: {e:?}"))?;
                    if let Some(b) = rect_to_box(&anchors[ai], r, image_width, image_height, 8, 2) {
                        out[ai] = Some(b);
                        break 'word_loop;
                    }
                }
            }
        }
    }

    if opts.log_misses {
        for (ai, b) in out.iter().enumerate() {
            if b.is_none() {
                eprintln!(
                    "scope: anchor not found via OCR label={:?} text={:?}",
                    anchors[ai].label, anchors[ai].text
                );
            }
        }
    }

    Ok(out)
}

#[cfg(not(windows))]
pub fn boxes_from_anchors_png(
    _png_path: &Path,
    _image_width: u32,
    _image_height: u32,
    anchors: &[ModelTextAnchor],
    _opts: BoxesFromAnchorsOpts,
) -> Result<Vec<Option<ModelBox>>, String> {
    Err(format!(
        "text anchors require Windows OCR (got {} anchors)",
        anchors.len()
    ))
}
