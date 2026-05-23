mod ai;
mod automation;
mod content_crop;
mod image_fingerprint;
#[cfg(windows)]
mod find_replace_exec;
mod macro_pipeline;
mod scroll_capture;
mod text_locate;

/// Last foreground `HWND` when a macro hotkey ran (used to refocus before find/replace execute).
#[derive(Default)]
pub(crate) struct MacroTargetHwnd(pub Mutex<Option<isize>>);

pub use automation::{AutomationActionKind, MacroMode, WriteApprovalIssued};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use screenshots::Screen;
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
#[cfg(windows)]
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
        GetDIBits, GetWindowDC, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, RGBQUAD, SRCCOPY,
    },
    UI::WindowsAndMessaging::{
        GetClientRect, GetForegroundWindow, GetWindow, IsIconic, IsWindow, SetForegroundWindow,
        GW_HWNDNEXT,
    },
};

use ai::types::AiChatParams;

fn load_dotenv() {
    let path = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/.env"));
    let _ = dotenvy::from_path(&path);
    let _ = dotenvy::dotenv();
}

/// Initial/fallback main chrome size; setup expands the transparent host to the monitor work area.
const OVERLAY_WIDTH: u32 = 340;

/// Wide macro result UI lives in a separate `macro-result` webview (screen top-right).
const MACRO_RESULT_LABEL: &str = "macro-result";
const MACRO_RESULT_WIDTH: u32 = 640;
const MACRO_RESULT_HEIGHT: u32 = 380;
const OVERLAY_LABEL: &str = "overlay";

/// Reserved global chord: clears highlights or advances to the next overlay step when we have multiple.
/// (Do not bind the same chord to a macro in `macros.json`.)
const OVERLAY_STEP_SHORTCUT: &str = "shift+Enter";

fn shortcut_key_normalize(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Multi-step overlays: Shift+Enter bumps `current`, re-emits that step's boxes; past the last step we dismiss.
///
/// **Per scroll slice:** `step_metas[i]` + `steps[i]` describe overlay boxes for that PNG (same index as
/// capture order); `step_slice_indices[i]` is the **PNG slice (0-based)** those boxes live on.
/// `viewport_slice` is the slice currently scrolled into view — updated each time we navigate.
/// [`CaptureMeta`] maps box coords to screen pixels for that slice’s dimensions.
#[derive(Clone)]
struct OverlayStepSession {
    step_metas: Vec<CaptureMeta>,
    /// One per step. Same length as `step_metas` / `steps`. Index into the original capture order.
    step_slice_indices: Vec<u32>,
    steps: Vec<Vec<ModelBox>>,
    current: usize,
    /// Matches last `emit_overlay_boxes` (true in edit mode when any box has `find` text).
    interactive: bool,
    /// Which capture slice the foreground window is currently scrolled to.
    viewport_slice: u32,
    /// Total slices captured this run. Used for safety bounds when rewinding.
    #[allow(dead_code)]
    total_slices: u32,
}

#[derive(Default)]
struct OverlayNavigatorInner {
    session: Option<OverlayStepSession>,
}

#[derive(Default)]
struct OverlayNavigator(Mutex<OverlayNavigatorInner>);

/// Parse a truthy env var (`1` / `true` / `yes`, case-insensitive). Anything else (including unset
/// and parse errors) is falsy.
fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        })
        .unwrap_or(false)
}

/// `SCOPE_MOCK_RETURN=1` enables verbose dev logging for the captured AI / mock response anchors
/// and the per-slice scroll navigation plan. Off by default to keep the dev terminal quiet.
fn mock_return_logging_enabled() -> bool {
    env_flag("SCOPE_MOCK_RETURN")
}

/// Initial/fallback main chrome height; setup expands the transparent host to the monitor work area.
const OVERLAY_HEIGHT: u32 = 336;
const MARGIN_PX: i32 = 16;

fn place_bottom_right(window: &WebviewWindow, width: u32, height: u32) -> tauri::Result<()> {
    let Some(monitor) = window.primary_monitor()? else {
        return Ok(());
    };
    let wa = monitor.work_area();
    let x = wa.position.x + wa.size.width as i32 - width as i32 - MARGIN_PX;
    let bottom = wa.position.y + wa.size.height as i32;
    let y = bottom - height as i32 - MARGIN_PX;
    window.set_position(PhysicalPosition::new(x, y))?;
    Ok(())
}

/// Expand the transparent main host across the monitor work area while keeping the orb's
/// bottom-right screen position consistent. CSS/Tauri click-through makes the empty area pass
/// through to the desktop, but the larger host lets sheets render like centered app modals.
fn place_scope_host_window(window: &WebviewWindow) -> tauri::Result<()> {
    let Some(monitor) = window.primary_monitor()? else {
        return place_bottom_right(window, OVERLAY_WIDTH, OVERLAY_HEIGHT);
    };
    let wa = monitor.work_area();
    let width = wa
        .size
        .width
        .saturating_sub((MARGIN_PX as u32).saturating_mul(2));
    let height = wa
        .size
        .height
        .saturating_sub((MARGIN_PX as u32).saturating_mul(2));
    window.set_size(PhysicalSize::new(
        width.max(OVERLAY_WIDTH),
        height.max(OVERLAY_HEIGHT),
    ))?;
    window.set_position(PhysicalPosition::new(
        wa.position.x + MARGIN_PX,
        wa.position.y + MARGIN_PX,
    ))?;
    Ok(())
}

pub(crate) fn scope_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let base = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    Ok(base.join("Scope"))
}

fn macros_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(scope_dir(app)?.join("macros.json"))
}

fn captures_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(scope_dir(app)?.join("captures"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureMeta {
    /// Target rect in screen physical pixels.
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// Captured image size in pixels (sanity check / conversion).
    pub image_width: u32,
    pub image_height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelBox {
    pub label: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// Which scroll-capture slice (0-based) this box belongs to when the model returns legacy `boxes`.
    #[serde(default)]
    pub slice_index: u32,
    /// `editSuggestion` mode: short rationale for find/replace (nametag).
    #[serde(default)]
    pub recommendation: String,
    #[serde(default, alias = "findText", alias = "find_text", alias = "oldText", alias = "old")]
    pub find: String,
    #[serde(
        default,
        alias = "replacement",
        alias = "newText",
        alias = "new_text",
        alias = "suggestedText",
        alias = "suggestion"
    )]
    pub replace: String,
}

/// Text the model wants highlighted; we locate it with Windows OCR when possible.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTextAnchor {
    pub label: String,
    /// Substring that should appear verbatim (or very close) in visible UI / OCR.
    #[serde(default, alias = "anchorText", alias = "visibleText", alias = "snippet")]
    pub text: String,
    /// When multiple scroll-capture PNGs are attached, which image (`0` = first/top) contains this text.
    #[serde(default)]
    pub slice_index: u32,
    #[serde(default)]
    pub recommendation: String,
    /// Literal find / replace for v1 execute (shown in result panel + overlay when present).
    #[serde(default, alias = "findText", alias = "find_text", alias = "oldText", alias = "old")]
    pub find: String,
    #[serde(
        default,
        alias = "replacement",
        alias = "newText",
        alias = "new_text",
        alias = "suggestedText",
        alias = "suggestion"
    )]
    pub replace: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelVisionResponse {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub anchors: Vec<ModelTextAnchor>,
    #[serde(default)]
    /// Legacy: model-supplied pixel boxes; used only when the model omits `anchors`.
    pub boxes: Vec<ModelBox>,
}

fn resolve_highlight_boxes(
    png_path: &Path,
    meta: &CaptureMeta,
    parsed: &ModelVisionResponse,
) -> Vec<ModelBox> {
    if !parsed.anchors.is_empty() {
        match text_locate::boxes_from_anchors_png(
            png_path,
            meta.image_width,
            meta.image_height,
            &parsed.anchors,
            text_locate::BoxesFromAnchorsOpts::default(),
        ) {
            Ok(v) => {
                let boxes: Vec<ModelBox> = v.into_iter().flatten().collect();
                if !boxes.is_empty() {
                    return boxes;
                }
                eprintln!("scope: OCR anchors: no matches");
            }
            Err(e) => eprintln!("scope: OCR anchors: {e}"),
        }
        // If the model supplied anchors, only draw boxes we can actually resolve from the image.
        // Legacy pixel boxes are often approximate and can look random when OCR misses.
        return vec![];
    }
    parsed.boxes.clone()
}

/// Spread legacy model `boxes` with [`ModelBox::slice_index`] into one overlay step per non-empty slice.
/// Returns the metas + boxes + the **slice index** (0-based) each step lives on.
fn group_legacy_boxes_by_slice(
    slices: &[(PathBuf, CaptureMeta)],
    parsed: &ModelVisionResponse,
) -> (Vec<CaptureMeta>, Vec<Vec<ModelBox>>, Vec<u32>) {
    let ns = slices.len().max(1);
    if parsed.boxes.is_empty() {
        return (vec![], vec![], vec![]);
    }
    let mut buckets: Vec<Vec<ModelBox>> = vec![vec![]; ns];
    for b in &parsed.boxes {
        let si = (b.slice_index as usize).min(ns.saturating_sub(1));
        let mut nb = b.clone();
        nb.slice_index = si as u32; // Normalize so each box agrees with its bucket.
        buckets[si].push(nb);
    }
    let mut step_metas = Vec::new();
    let mut steps = Vec::new();
    let mut indices = Vec::new();
    for (si, bs) in buckets.into_iter().enumerate() {
        if !bs.is_empty() {
            let m = slices
                .get(si)
                .map(|(_, m)| m.clone())
                .unwrap_or_else(|| slices[0].1.clone());
            step_metas.push(m);
            steps.push(bs);
            indices.push(si as u32);
        }
    }
    (step_metas, steps, indices)
}

/// Probe order for OCR: preferred [`ModelTextAnchor::slice_index`] first when in range, else top-to-bottom.
fn anchor_probe_slice_indices(num_slices: usize, preferred_slice_index: u32) -> Vec<usize> {
    let n = num_slices;
    if n == 0 {
        return vec![];
    }
    let p = preferred_slice_index as usize;
    if p < n {
        let mut o = vec![p];
        o.extend((0..n).filter(|&i| i != p));
        o
    } else {
        (0..n).collect()
    }
}

#[cfg(windows)]
fn assign_anchors_to_slices(
    slices: &[(PathBuf, CaptureMeta)],
    parsed: &ModelVisionResponse,
) -> (Vec<CaptureMeta>, Vec<Vec<ModelBox>>, Vec<u32>) {
    use std::collections::BTreeMap;

    let mut assignments: Vec<Vec<ModelBox>> = vec![vec![]; slices.len()];
    let mut placed = vec![false; parsed.anchors.len()];
    if slices.is_empty() {
        return (vec![], vec![], vec![]);
    }
    let last_si = slices.len() - 1;

    // Phase 1 — batch by hinted slice so the OCR resolver can de-duplicate among anchors that
    // share `text`. Without this, two anchors with text="[Replace this]" on the same slice both
    // pick the first occurrence and we end up "replacing" one placeholder twice.
    let mut by_hint: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (ai, anchor) in parsed.anchors.iter().enumerate() {
        let hint = (anchor.slice_index as usize).min(last_si);
        by_hint.entry(hint).or_default().push(ai);
    }
    for (si, ais) in &by_hint {
        let (path, meta) = &slices[*si];
        let local: Vec<ModelTextAnchor> = ais.iter().map(|i| parsed.anchors[*i].clone()).collect();
        match crate::text_locate::boxes_from_anchors_png(
            path,
            meta.image_width,
            meta.image_height,
            &local,
            crate::text_locate::BoxesFromAnchorsOpts::default(),
        ) {
            Ok(opts) => {
                for (idx_in_local, opt) in opts.into_iter().enumerate() {
                    if let Some(mut b) = opt {
                        b.slice_index = *si as u32;
                        assignments[*si].push(b);
                        placed[ais[idx_in_local]] = true;
                    }
                }
            }
            Err(e) => {
                eprintln!("scope: OCR anchors on slice {si}: {e}");
            }
        }
    }

    // Phase 2 — for anchors that didn't land in their hinted slice (e.g. AI got the slice
    // wrong, or the placeholder was visually clipped at the slice edge), probe other slices.
    // No cross-call dedup here — uncommon path, simpler to keep linear.
    for (ai, anchor) in parsed.anchors.iter().enumerate() {
        if placed[ai] {
            continue;
        }
        let probe = anchor_probe_slice_indices(slices.len(), anchor.slice_index);
        for si in probe {
            let (path, meta) = &slices[si];
            match crate::text_locate::boxes_from_anchors_png(
                path,
                meta.image_width,
                meta.image_height,
                std::slice::from_ref(anchor),
                crate::text_locate::BoxesFromAnchorsOpts { log_misses: false },
            ) {
                Ok(opts) => {
                    if let Some(Some(mut b)) = opts.into_iter().next() {
                        b.slice_index = si as u32;
                        assignments[si].push(b);
                        placed[ai] = true;
                        break;
                    }
                }
                Err(_) => {}
            }
        }
        if !placed[ai] {
            eprintln!(
                "scope: anchor not found on any capture PNG (OCR miss — use a shorter literal phrase visible in the image, not summary text): {:?}",
                anchor.text.chars().take(80).collect::<String>()
            );
        }
    }
    let mut step_metas = vec![];
    let mut steps = vec![];
    let mut indices = vec![];
    for (si, bs) in assignments.into_iter().enumerate() {
        if !bs.is_empty() {
            step_metas.push(slices[si].1.clone());
            steps.push(bs);
            indices.push(si as u32);
        }
    }
    (step_metas, steps, indices)
}

fn overlay_step_box_count(steps: &[Vec<ModelBox>]) -> usize {
    steps.iter().map(|v| v.len()).sum()
}

/// Build per–scroll-slice overlay steps. Single slice uses [`resolve_highlight_boxes`]; multi-slice
/// assigns anchors top→bottom across PNGs or groups legacy boxes by `slice_index`.
///
/// Returns `(per-step capture metas, per-step boxes, per-step slice indices)`. All three are
/// the same length; slice indices are 0-based into the original capture order.
fn resolve_highlight_boxes_for_slices(
    slices: &[(PathBuf, CaptureMeta)],
    parsed: &ModelVisionResponse,
) -> (Vec<CaptureMeta>, Vec<Vec<ModelBox>>, Vec<u32>) {
    if slices.is_empty() {
        return (vec![], vec![], vec![]);
    }
    if slices.len() == 1 {
        let mut boxes = resolve_highlight_boxes(&slices[0].0, &slices[0].1, parsed);
        for b in &mut boxes {
            b.slice_index = 0;
        }
        return (vec![slices[0].1.clone()], vec![boxes], vec![0]);
    }
    #[cfg(windows)]
    {
        // Prefer **anchors → OCR**: produces a tight box that hugs the actual on-screen text.
        // If anchors are present, never fall back to legacy pixel boxes when OCR misses.
        if !parsed.anchors.is_empty() {
            let (m, s, idx) = assign_anchors_to_slices(slices, parsed);
            if !s.is_empty() {
                return (m, s, idx);
            }
            return (vec![], vec![], vec![]);
        }
        if !parsed.boxes.is_empty() {
            let (m, s, idx) = group_legacy_boxes_by_slice(slices, parsed);
            if !s.is_empty() {
                return (m, s, idx);
            }
        }
        let mut boxes = resolve_highlight_boxes(&slices[0].0, &slices[0].1, parsed);
        for b in &mut boxes {
            b.slice_index = 0;
        }
        return (vec![slices[0].1.clone()], vec![boxes], vec![0]);
    }
    #[cfg(not(windows))]
    {
        // No OCR: if anchors exist, do not draw legacy boxes as substitutes for unresolved text.
        if !parsed.anchors.is_empty() {
            return (vec![], vec![], vec![]);
        }
        // Legacy boxes are only trusted when the model omitted anchors entirely.
        if !parsed.boxes.is_empty() {
            let (m, s, idx) = group_legacy_boxes_by_slice(slices, parsed);
            if !s.is_empty() {
                return (m, s, idx);
            }
        }
        let mut boxes = resolve_highlight_boxes(&slices[0].0, &slices[0].1, parsed);
        for b in &mut boxes {
            b.slice_index = 0;
        }
        (vec![slices[0].1.clone()], vec![boxes], vec![0])
    }
}

/// Path string for Help UI: Windows `%LOCALAPPDATA%\…`, elsewhere `~/…` when under `$HOME`.
fn path_for_help_display(path: &Path) -> String {
    let path_str = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let prefix = local.trim_end_matches(['\\', '/']);
            if path_str.len() >= prefix.len()
                && path_str[..prefix.len()].eq_ignore_ascii_case(prefix)
            {
                let rest = path_str[prefix.len()..].trim_start_matches(['\\', '/']);
                return format!("%LOCALAPPDATA%\\{rest}");
            }
        }
        return path_str.into_owned();
    }
    #[cfg(not(windows))]
    {
        if let Ok(home) = std::env::var("HOME") {
            let prefix = home.trim_end_matches('/');
            if path_str.len() >= prefix.len()
                && path_str[..prefix.len()].eq_ignore_ascii_case(prefix)
            {
                let rest = path_str[prefix.len()..].trim_start_matches('/');
                return format!("~/{rest}");
            }
        }
        path_str.into_owned()
    }
}

/// Client area in **physical screen pixels** (matches `BitBlt` from the screen DC and Tauri `PhysicalPosition` / `PhysicalSize`).
///
/// `GetClientRect` alone is in **logical** client units on DPI-aware windows; using those numbers for `BitBlt` extent and
/// overlay sizing misaligns boxes (often “up and to the left” on scaled displays). Map both corners with `ClientToScreen`.
#[cfg(windows)]
fn hwnd_client_rect_on_screen(hwnd: HWND) -> Result<(i32, i32, u32, u32), String> {
    unsafe {
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc).map_err(|e| e.to_string())?;

        let mut tl = POINT {
            x: rc.left,
            y: rc.top,
        };
        if !ClientToScreen(hwnd, &mut tl).as_bool() {
            return Err("ClientToScreen failed (tl)".to_string());
        }

        // `RECT` right/bottom are exclusive; this corner is the physical span of the client area.
        let mut br = POINT {
            x: rc.right,
            y: rc.bottom,
        };
        if !ClientToScreen(hwnd, &mut br).as_bool() {
            return Err("ClientToScreen failed (br)".to_string());
        }

        let width = (br.x - tl.x).unsigned_abs();
        let height = (br.y - tl.y).unsigned_abs();

        if width == 0 || height == 0 {
            return Err("capture rect is empty after ClientToScreen".to_string());
        }

        Ok((tl.x, tl.y, width, height))
    }
}

/// HWND to aim wheel events at: prefer the macro's saved document, else foreground, with retries.
#[cfg(windows)]
pub(crate) fn resolve_wheel_target_hwnd(stored_hwnd: Option<isize>) -> Result<HWND, String> {
    let focus_settle_ms: u64 = std::env::var("SCOPE_SCROLL_FOCUS_SETTLE_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(80);

    let hwnd_usable = |hwnd: HWND| -> bool {
        if hwnd.0.is_null() {
            return false;
        }
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                return false;
            }
            if IsIconic(hwnd).as_bool() {
                return false;
            }
        }
        hwnd_client_rect_on_screen(hwnd).is_ok()
    };

    for attempt in 0..3u32 {
        if let Some(raw) = stored_hwnd.filter(|&p| p != 0) {
            let h = HWND(raw as *mut _);
            unsafe {
                let _ = SetForegroundWindow(h);
            }
            std::thread::sleep(Duration::from_millis(focus_settle_ms));
            if hwnd_usable(h) {
                return Ok(h);
            }
        }
        unsafe {
            let fg = GetForegroundWindow();
            if hwnd_usable(fg) {
                return Ok(fg);
            }
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    Err(
        "No window with a visible client area to scroll — click the document, then try Shift+Enter again."
            .into(),
    )
}

/// Synchronous BitBlt of `(left, top, width, height)` into a top-down RGBA buffer (PNG-ready
/// without the PNG round-trip). Exposed so the scroll-capture loop can pipeline encoding off the
/// hot path while still using the same GDI code that powers single-shot captures.
#[cfg(windows)]
pub(crate) fn capture_rect_to_rgba(
    left: i32,
    top: i32,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("capture rect is empty".to_string());
    }

    unsafe {
        let hdc_screen: HDC = GetWindowDC(None);
        if hdc_screen.0.is_null() {
            return Err("GetWindowDC failed".to_string());
        }

        let hdc_mem: HDC = CreateCompatibleDC(Some(hdc_screen));
        if hdc_mem.0.is_null() {
            let _ = ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleDC failed".to_string());
        }

        let hbmp: HBITMAP = CreateCompatibleBitmap(hdc_screen, width as i32, height as i32);
        if hbmp.0.is_null() {
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleBitmap failed".to_string());
        }

        let old: HGDIOBJ = SelectObject(hdc_mem, HGDIOBJ(hbmp.0));
        let ok = BitBlt(
            hdc_mem,
            0,
            0,
            width as i32,
            height as i32,
            Some(hdc_screen),
            left,
            top,
            SRCCOPY,
        );

        let _ = SelectObject(hdc_mem, old);

        if ok.is_err() {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
            return Err("BitBlt failed".to_string());
        }

        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0 as u32,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            }],
        };

        let mut buf = vec![0u8; (width * height * 4) as usize];
        let lines = GetDIBits(
            hdc_mem,
            hbmp,
            0,
            height as u32,
            Some(buf.as_mut_ptr() as *mut _),
            &mut bi,
            DIB_RGB_COLORS,
        );

        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(None, hdc_screen);

        if lines == 0 {
            return Err("GetDIBits failed".to_string());
        }

        // Convert BGRA -> RGBA in place.
        for px in buf.chunks_exact_mut(4) {
            let b = px[0];
            let r = px[2];
            px[0] = r;
            px[2] = b;
            px[3] = 255;
        }

        Ok(buf)
    }
}

/// Unique on-disk path for a capture PNG (microsecond-precision so back-to-back captures don't collide).
#[cfg(windows)]
pub(crate) fn next_capture_png_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = captures_dir(app)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let us = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_micros();
    Ok(dir.join(format!("capture-active-{us}.png")))
}

#[cfg(windows)]
fn capture_rect_png(
    app: &AppHandle,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
) -> Result<(PathBuf, CaptureMeta), String> {
    let buf = capture_rect_to_rgba(left, top, width, height)?;
    let path = next_capture_png_path(app)?;
    let img = image::RgbaImage::from_raw(width, height, buf)
        .ok_or_else(|| "failed to build RGBA image".to_string())?;
    img.save(&path).map_err(|e| e.to_string())?;
    let meta = CaptureMeta {
        left,
        top,
        width,
        height,
        image_width: width,
        image_height: height,
    };
    Ok((path, meta))
}

#[cfg(windows)]
fn capture_active_window_impl(app: &AppHandle) -> Result<(PathBuf, CaptureMeta), String> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return Err("No foreground window".to_string());
        }
        let (left, top, width, height) = hwnd_client_rect_on_screen(hwnd)?;
        capture_rect_png(app, left, top, width, height)
    }
}

#[cfg(not(windows))]
fn capture_active_window_impl(_app: &AppHandle) -> Result<(PathBuf, CaptureMeta), String> {
    Err("Active window capture is only implemented on Windows right now.".to_string())
}

/// Remove `capture-*.png` files in the captures folder older than one week (by last modified time).
fn prune_captures_older_than_week(app: &tauri::AppHandle) {
    let Ok(dir) = captures_dir(app) else {
        return;
    };
    if !dir.is_dir() {
        return;
    }
    let now = SystemTime::now();
    let max_age = Duration::from_secs(7 * 24 * 60 * 60);
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !name.starts_with("capture-") || !name.ends_with(".png") {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let modified = meta.modified().unwrap_or_else(|_| SystemTime::UNIX_EPOCH);
        if let Ok(age) = now.duration_since(modified) {
            if age > max_age {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MacroDef {
    pub id: String,
    pub name: String,
    /// Legacy label field (ignored in UI); kept so old `macros.json` still deserializes.
    #[serde(default)]
    pub trigger: String,
    /// User intent / instructions sent to the model.
    pub description: String,
    /// Global hotkey for this macro, e.g. `ctrl+shift+m` (same format as Tauri global-shortcut). Empty = none.
    #[serde(default)]
    pub shortcut: String,
    /// `read` = capture + overlay only. `editSuggestion` = future find/replace + execute (all writes gated by approval tokens).
    #[serde(default)]
    pub mode: MacroMode,
    /// Windows: wheel-scroll the foreground window and capture multiple vertical slices (PNG) for long documents.
    #[serde(default)]
    pub scroll_capture: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct MacrosFile {
    macros: Vec<MacroDef>,
}

fn default_macros() -> Vec<MacroDef> {
    vec![MacroDef {
        id: "example-email".into(),
        name: "Polish email".into(),
        trigger: String::new(),
        description: "Capture the screen and ask the model to improve tone and clarity.".into(),
        shortcut: "ctrl+shift+m".into(),
        mode: MacroMode::Read,
        scroll_capture: false,
    }]
}

fn load_macros_impl(app: &AppHandle) -> Result<Vec<MacroDef>, String> {
    let path = macros_path(app)?;
    if !path.exists() {
        return Ok(default_macros());
    }
    let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let parsed: MacrosFile = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let mut macros = parsed.macros;
    // Backward-compat migration: older `macros.json` files won't have `shortcut`.
    // If *no* shortcuts are configured, assign the default to the first macro so the app stays usable.
    let any_shortcut = macros.iter().any(|m| !m.shortcut.trim().is_empty());
    if !any_shortcut {
        if let Some(first) = macros.first_mut() {
            first.shortcut = "ctrl+shift+m".into();
            // Best-effort write; don't fail load if disk write fails.
            if let Ok(dir) = scope_dir(app) {
                let _ = fs::create_dir_all(&dir);
                let body = MacrosFile {
                    macros: macros.clone(),
                };
                if let Ok(json) = serde_json::to_string_pretty(&body) {
                    let _ = fs::write(&path, json);
                }
            }
        }
    }
    Ok(macros)
}

fn macro_by_id(app: &AppHandle, id: &str) -> Option<MacroDef> {
    load_macros_impl(app)
        .ok()
        .and_then(|v| v.into_iter().find(|m| m.id == id))
}

fn validate_macros_for_save(macros: &[MacroDef]) -> Result<(), String> {
    use std::collections::HashSet;
    let mut seen = HashSet::new();
    for m in macros {
        let raw = m.shortcut.trim();
        let s = shortcut_key_normalize(raw);
        if s.is_empty() {
            continue;
        }
        if !seen.insert(s.clone()) {
            return Err(format!(
                "Duplicate hotkey: `{s}` (only one macro per shortcut)."
            ));
        }
        if s == shortcut_key_normalize(OVERLAY_STEP_SHORTCUT) {
            return Err(format!(
                "`{s}` is reserved for Scope (Shift+Enter: clear highlights / next overlay step)."
            ));
        }
        if let Err(e) = s.parse::<tauri_plugin_global_shortcut::Shortcut>() {
            return Err(format!("Invalid hotkey `{s}`: {e}"));
        }
    }
    Ok(())
}

fn canonicalize_macro_shortcuts(macros: &mut [MacroDef]) {
    for m in macros {
        m.shortcut = shortcut_key_normalize(&m.shortcut);
    }
}

fn register_overlay_step_shortcut(app: &AppHandle) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

    let gs = app.global_shortcut();
    let chord = OVERLAY_STEP_SHORTCUT;
    chord
        .parse::<tauri_plugin_global_shortcut::Shortcut>()
        .map_err(|e| format!("register overlay step shortcut: invalid `{chord}`: {e}"))?;

    gs.on_shortcut(chord, move |app, _, ev| {
        if ev.state == ShortcutState::Pressed {
            let app = app.clone();
            std::thread::spawn(move || {
                // During scroll capture, Shift+Enter means "stop capturing" — not overlay step.
                if scroll_capture::scroll_capture_in_progress() {
                    scroll_capture::cancel_scroll_capture_from_user();
                    return;
                }
                overlay_shift_enter(&app);
            });
        }
    })
    .map_err(|e| format!("register `{chord}` (overlay advance): {e}"))?;
    Ok(())
}

/// Re-register OS global shortcuts from `macros.json` (call after save and on startup).
fn sync_macro_shortcuts(app: &AppHandle) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

    let gs = app.global_shortcut();
    gs.unregister_all()
        .map_err(|e| format!("unregister shortcuts: {e}"))?;

    let mut macros = load_macros_impl(app).unwrap_or_else(|_| default_macros());
    canonicalize_macro_shortcuts(&mut macros);
    for m in macros {
        let chord = m.shortcut;
        if chord.is_empty() {
            continue;
        }
        let id = m.id.clone();
        gs.on_shortcut(chord.as_str(), move |app, _, ev| {
            if ev.state == ShortcutState::Pressed {
                #[cfg(windows)]
                resolve_and_save_macro_target_hwnd(&app);
                run_macro_hotkey_flow(app, id.clone());
            }
        })
        .map_err(|e| format!("register `{chord}`: {e}"))?;
    }
    register_overlay_step_shortcut(app)?;
    Ok(())
}

/// Preview/apply hotkeys without writing to disk (used for live updates in the Menu).
#[tauri::command]
fn apply_macro_hotkeys(app: tauri::AppHandle, mut macros: Vec<MacroDef>) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

    canonicalize_macro_shortcuts(&mut macros);
    validate_macros_for_save(&macros)?;

    let gs = app.global_shortcut();
    gs.unregister_all()
        .map_err(|e| format!("unregister shortcuts: {e}"))?;

    for m in macros {
        let chord = m.shortcut;
        if chord.is_empty() {
            continue;
        }
        let id = m.id.clone();
        gs.on_shortcut(chord.as_str(), move |app, _, ev| {
            if ev.state == ShortcutState::Pressed {
                #[cfg(windows)]
                resolve_and_save_macro_target_hwnd(&app);
                run_macro_hotkey_flow(app, id.clone());
            }
        })
        .map_err(|e| format!("register `{chord}`: {e}"))?;
    }

    register_overlay_step_shortcut(&app)?;
    Ok(())
}

/// One model anchor with optional edit metadata (macro result panel; execute later).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditTargetSummary {
    pub label: String,
    pub anchor_text: String,
    pub recommendation: String,
    pub find: String,
    pub replace: String,
}

/// Payload for `scope:macro-busy` — orb progress / spinner while a macro runs.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroBusyPayload {
    pub busy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
}

pub(crate) fn emit_macro_busy(
    app: &AppHandle,
    busy: bool,
    progress: Option<f32>,
    phase: Option<&str>,
) {
    let payload = MacroBusyPayload {
        busy,
        progress: progress.map(|p| p.clamp(0.0, 1.0)),
        phase: phase.map(str::to_string),
    };
    let _ = app.emit_to("main", "scope:macro-busy", payload);
}

struct MacroBusyGuard {
    app: AppHandle,
}

impl MacroBusyGuard {
    fn begin(app: &AppHandle) -> Self {
        emit_macro_busy(app, true, Some(0.0), Some("capture"));
        Self {
            app: app.clone(),
        }
    }
}

impl Drop for MacroBusyGuard {
    fn drop(&mut self) {
        emit_macro_busy(&self.app, false, None, None);
    }
}

/// Payload for `scope:macro-flow-result` — UI shows macro name, prompt, and model reply.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroFlowResult {
    pub macro_name: String,
    pub prompt_sent: String,
    pub reply: String,
    pub capture_ok: bool,
    pub capture_error: Option<String>,
    pub macro_mode: MacroMode,
    /// Present for `editSuggestion` when model JSON parsed; preview of find/replace before execute.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit_targets: Option<Vec<EditTargetSummary>>,
}

fn place_macro_result_top_right(win: &WebviewWindow) -> tauri::Result<()> {
    let Some(monitor) = win.primary_monitor()? else {
        return Ok(());
    };
    let wa = monitor.work_area();
    let x = wa.position.x + wa.size.width as i32 - MACRO_RESULT_WIDTH as i32 - MARGIN_PX;
    let y = wa.position.y + MARGIN_PX;
    win.set_position(PhysicalPosition::new(x, y))?;
    Ok(())
}

/// Show or update the wide `macro-result` window (off the hotkey thread to avoid WebView2 deadlocks).
fn show_macro_result_window(app: &AppHandle, payload: MacroFlowResult) -> Result<(), String> {
    let label = MACRO_RESULT_LABEL;
    let (window, just_created) = if let Some(w) = app.get_webview_window(label) {
        (w, false)
    } else {
        let w = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
            .title("Scope")
            .inner_size(MACRO_RESULT_WIDTH as f64, MACRO_RESULT_HEIGHT as f64)
            .min_inner_size(MACRO_RESULT_WIDTH as f64, MACRO_RESULT_HEIGHT as f64)
            .max_inner_size(MACRO_RESULT_WIDTH as f64, MACRO_RESULT_HEIGHT as f64)
            .resizable(false)
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .shadow(false)
            .visible(false)
            .build()
            .map_err(|e| e.to_string())?;
        (w, true)
    };

    window
        .set_size(PhysicalSize::new(MACRO_RESULT_WIDTH, MACRO_RESULT_HEIGHT))
        .map_err(|e| e.to_string())?;
    place_macro_result_top_right(&window).map_err(|e| e.to_string())?;

    if just_created {
        window.show().map_err(|e| e.to_string())?;
        // Let the webview mount and register `listen` before the first emit.
        std::thread::sleep(Duration::from_millis(200));
    }

    app.emit_to(label, "scope:macro-flow-result", payload)
        .map_err(|e| e.to_string())?;

    if !just_created {
        window.show().map_err(|e| e.to_string())?;
    }
    let _ = window.set_focus();
    Ok(())
}

/// Bring the macro-result webview above other Scope windows (read + highlights: overlay is fullscreen + always-on-top).
fn focus_macro_result_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MACRO_RESULT_LABEL) {
        let _ = place_macro_result_top_right(&w);
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Returns `(window, just_created)`. On first creation, waits for WebView2 + React `listen` to attach
/// (StrictMode unmount/remount can drop the first listener; macro-result uses a similar delay).
fn show_overlay_window(
    app: &AppHandle,
    meta: &CaptureMeta,
    interactive: bool,
) -> Result<(WebviewWindow, bool), String> {
    let label = OVERLAY_LABEL;
    let (window, just_created) = if let Some(w) = app.get_webview_window(label) {
        (w, false)
    } else {
        let w = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
            .title("Scope Overlay")
            .inner_size(meta.width as f64, meta.height as f64)
            .min_inner_size(meta.width as f64, meta.height as f64)
            .max_inner_size(meta.width as f64, meta.height as f64)
            .resizable(false)
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .shadow(false)
            .visible(false)
            .build()
            .map_err(|e| e.to_string())?;
        (w, true)
    };

    window
        .set_position(PhysicalPosition::new(meta.left, meta.top))
        .map_err(|e| e.to_string())?;
    window
        .set_size(PhysicalSize::new(meta.width, meta.height))
        .map_err(|e| e.to_string())?;
    window
        .set_ignore_cursor_events(!interactive)
        .map_err(|e| e.to_string())?;

    if just_created {
        window.show().map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(450));
    } else {
        window.show().map_err(|e| e.to_string())?;
    }
    Ok((window, just_created))
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct OverlayBoxEmit {
    id: u32,
    label: String,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    recommendation: String,
    find: String,
    replace: String,
    can_execute: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct OverlayBoxesPayload {
    image_width: u32,
    image_height: u32,
    interactive: bool,
    boxes: Vec<OverlayBoxEmit>,
}

fn emit_overlay_boxes(
    app: &AppHandle,
    meta: &CaptureMeta,
    boxes: &[ModelBox],
    interactive: bool,
) -> Result<(), String> {
    let out: Vec<OverlayBoxEmit> = boxes
        .iter()
        .enumerate()
        .map(|(i, b)| OverlayBoxEmit {
            id: i as u32,
            label: b.label.clone(),
            x: b.x,
            y: b.y,
            w: b.w,
            h: b.h,
            recommendation: b.recommendation.clone(),
            find: b.find.clone(),
            replace: b.replace.clone(),
            can_execute: interactive && !b.find.trim().is_empty(),
        })
        .collect();
    let payload = OverlayBoxesPayload {
        image_width: meta.image_width,
        image_height: meta.image_height,
        interactive,
        boxes: out,
    };
    app.emit_to(OVERLAY_LABEL, "scope:overlay-boxes", payload)
        .map_err(|e| e.to_string())
}

fn overlay_dismiss_impl(app: &AppHandle) {
    let mut meta_opt = None;
    if let Some(nav) = app.try_state::<OverlayNavigator>() {
        if let Ok(mut g) = nav.0.lock() {
            meta_opt = g
                .session
                .as_ref()
                .and_then(|s| s.step_metas.first().cloned());
            g.session = None;
        }
    }
    if let Some(ref m) = meta_opt {
        let _ = emit_overlay_boxes(app, m, &[], false);
    }
    if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
        let _ = w.hide();
    }
}

fn overlay_begin_session(
    app: &AppHandle,
    step_metas: Vec<CaptureMeta>,
    step_slice_indices: Vec<u32>,
    steps: Vec<Vec<ModelBox>>,
    interactive: bool,
    total_slices: u32,
    viewport_slice: u32,
) {
    if step_metas.len() != steps.len()
        || step_slice_indices.len() != steps.len()
        || step_metas.is_empty()
    {
        eprintln!(
            "scope: overlay_begin_session: empty or mismatched step_metas / steps / slice indices"
        );
        return;
    }
    let Some(nav) = app.try_state::<OverlayNavigator>() else {
        return;
    };
    let Ok(mut g) = nav.0.lock() else {
        return;
    };
    g.session = Some(OverlayStepSession {
        step_metas,
        step_slice_indices,
        steps,
        current: 0,
        interactive,
        viewport_slice,
        total_slices,
    });
}

/// Slice-stride wheel deltas to get from `current_slice` to `target_slice`. When the target is
/// **above** the current viewport, rewind to (just above) slice 0 first — document clamps at the
/// top, so over-rewinding is safe and reliable — and then scroll down to `target_slice`. Going from
/// above also avoids any short / partial last-slice landing trap.
fn slice_navigation_plan(current_slice: u32, target_slice: u32) -> (usize, usize) {
    if target_slice == current_slice {
        return (0, 0);
    }
    if target_slice > current_slice {
        return (0, (target_slice - current_slice) as usize);
    }
    // target < current: rewind to top (one extra stride for safety), then scroll down to target.
    (
        (current_slice as usize).saturating_add(1),
        target_slice as usize,
    )
}

/// Scroll so the viewport lands on `target_slice`. When `wheel_hwnd` is set (macro document),
/// wheel synthesis uses that window’s client center and brings it to the foreground first — required
/// when a topmost overlay would otherwise receive `SendInput` wheel events at the cursor.
#[cfg(windows)]
fn scroll_to_target_slice(
    app: &AppHandle,
    current_slice: u32,
    target_slice: u32,
    wheel_hwnd: Option<isize>,
) -> Result<u32, String> {
    let (up, down) = slice_navigation_plan(current_slice, target_slice);
    if mock_return_logging_enabled() {
        eprintln!(
            "scope[nav]: viewport={current_slice} → target={target_slice} plan=up({up}) + down({down})"
        );
    }
    if up > 0 {
        scroll_capture::scroll_n_slices_up_like_capture_hwnd(app, wheel_hwnd, up)?;
    }
    if down > 0 {
        scroll_capture::scroll_n_slices_down_like_capture_hwnd(app, wheel_hwnd, down)?;
    }
    Ok(target_slice)
}

#[cfg(not(windows))]
fn scroll_to_target_slice(
    _app: &AppHandle,
    _current_slice: u32,
    target_slice: u32,
    _wheel_hwnd: Option<isize>,
) -> Result<u32, String> {
    Ok(target_slice)
}

/// Wheel navigation uses [`GetForegroundWindow`](windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow);
/// call this before [`overlay_shift_enter`] when the user acted from the overlay (e.g. Deny).
#[cfg(windows)]
fn refocus_macro_document(macro_target: &MacroTargetHwnd) {
    let Ok(guard) = macro_target.0.lock() else {
        return;
    };
    let Some(hwnd_raw) = *guard else {
        return;
    };
    unsafe {
        let _ = SetForegroundWindow(HWND(hwnd_raw as *mut _));
    }
}

/// Global **Shift+Enter**: next overlay step, or dismiss if there is none / past the last step.
/// Scrolls the foreground window so the viewport matches the next step's slice.
fn overlay_shift_enter(app: &AppHandle) {
    /// What we need to drive the wheel + redraw outside the navigator lock.
    struct Advance {
        meta: CaptureMeta,
        boxes: Vec<ModelBox>,
        interactive: bool,
        current_viewport: u32,
        target_slice: u32,
    }

    let advance: Option<Advance> = {
        let Some(nav) = app.try_state::<OverlayNavigator>() else {
            overlay_dismiss_impl(app);
            return;
        };
        let Ok(mut g) = nav.0.lock() else {
            return;
        };
        let Some(sess) = g.session.as_mut() else {
            drop(g);
            overlay_dismiss_impl(app);
            return;
        };
        let interactive = sess.interactive;
        sess.current += 1;
        if sess.current >= sess.steps.len() {
            g.session = None;
            None
        } else {
            Some(Advance {
                meta: sess.step_metas[sess.current].clone(),
                boxes: sess.steps[sess.current].clone(),
                interactive,
                current_viewport: sess.viewport_slice,
                target_slice: sess.step_slice_indices[sess.current],
            })
        }
    };

    let Some(a) = advance else {
        overlay_dismiss_impl(app);
        return;
    };

    if mock_return_logging_enabled() {
        eprintln!(
            "scope[nav]: shift_enter → next step on slice {} (viewport was {})",
            a.target_slice, a.current_viewport
        );
    }

    let wheel_hwnd: Option<isize> = app
        .try_state::<MacroTargetHwnd>()
        .and_then(|t| t.0.lock().ok().and_then(|g| *g));

    #[cfg(windows)]
    {
        if let Some(t) = app.try_state::<MacroTargetHwnd>() {
            refocus_macro_document(&t);
        }
        if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
            let _ = w.hide();
        }
        let overlay_hide_ms: u64 = std::env::var("SCOPE_OVERLAY_HIDE_BEFORE_SCROLL_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(120);
        std::thread::sleep(Duration::from_millis(overlay_hide_ms));
    }

    // Drive the wheel **without** holding the navigator lock — scroll math can take hundreds of ms.
    let new_viewport =
        match scroll_to_target_slice(app, a.current_viewport, a.target_slice, wheel_hwnd) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("scope: overlay scroll to next slice: {e}");
                // Do not advance viewport when scroll failed — highlights would be on the wrong slice.
                a.current_viewport
            }
        };

    // Commit the new viewport position so subsequent Shift+Enter math is correct.
    if let Some(nav) = app.try_state::<OverlayNavigator>() {
        if let Ok(mut g) = nav.0.lock() {
            if let Some(sess) = g.session.as_mut() {
                sess.viewport_slice = new_viewport;
            }
        }
    }

    if let Err(e) = show_overlay_window(app, &a.meta, a.interactive) {
        eprintln!("scope: overlay step window: {e}");
    }
    if let Err(e) = emit_overlay_boxes(app, &a.meta, &a.boxes, a.interactive) {
        eprintln!("scope: overlay step emit: {e}");
    }
    std::thread::sleep(Duration::from_millis(80));
    let _ = emit_overlay_boxes(app, &a.meta, &a.boxes, a.interactive);
}

/// After execute finishes: remove the completed highlight from the session, re-emit remaining boxes,
/// show + refocus the document. When the current step has no boxes left, run [`overlay_shift_enter`]
/// (next scroll slice / step, or dismiss — same as global Shift+Enter).
#[cfg(windows)]
fn post_edit_execute_overlay_ui(app: &AppHandle, hwnd_raw: isize, box_id: u32, ok: bool) {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::SetForegroundWindow};

    let hwnd = HWND(hwnd_raw as *mut _);

    let show_overlay = || {
        if let Some(overlay) = app.get_webview_window(OVERLAY_LABEL) {
            let _ = overlay.show();
        }
    };

    let refocus_doc = || unsafe {
        let _ = SetForegroundWindow(hwnd);
    };

    if !ok {
        show_overlay();
        refocus_doc();
        return;
    }

    let removed = {
        let Some(nav) = app.try_state::<OverlayNavigator>() else {
            show_overlay();
            refocus_doc();
            return;
        };
        let Ok(mut g) = nav.0.lock() else {
            show_overlay();
            refocus_doc();
            return;
        };
        let Some(sess) = g.session.as_mut() else {
            drop(g);
            show_overlay();
            refocus_doc();
            return;
        };
        if sess.current >= sess.steps.len() {
            drop(g);
            show_overlay();
            refocus_doc();
            return;
        }
        let step = &mut sess.steps[sess.current];
        let bi = box_id as usize;
        if bi >= step.len() {
            drop(g);
            show_overlay();
            refocus_doc();
            return;
        }
        step.remove(bi);
        let step_empty = step.is_empty();
        let meta = sess.step_metas[sess.current].clone();
        let remaining = step.clone();
        let interactive = sess.interactive;
        drop(g);
        Some((step_empty, meta, remaining, interactive))
    };

    let Some((step_empty, meta, remaining, interactive)) = removed else {
        return;
    };

    if step_empty {
        overlay_shift_enter(app);
        refocus_doc();
        return;
    }

    if let Err(e) = emit_overlay_boxes(app, &meta, &remaining, interactive) {
        eprintln!("scope: post-edit re-emit: {e}");
    }
    show_overlay();
    refocus_doc();
}

/// True if `hwnd` is our Scope toolbars / overlay / macro-result webview — not the document under test.
#[cfg(windows)]
fn hwnd_is_scope_chrome(app: &AppHandle, hwnd: HWND) -> bool {
    let hwnd_p = hwnd.0 as isize;
    for label in ["main", MACRO_RESULT_LABEL, OVERLAY_LABEL] {
        if let Some(w) = app.get_webview_window(label) {
            if let Ok(h) = w.hwnd() {
                // Tauri may pull a different `windows` crate version — compare raw pointer bits.
                if h.0 as isize == hwnd_p {
                    return true;
                }
            }
        }
    }
    false
}

/// Prefer the window the user was **working in** before the hotkey. After the chord, focus may sit
/// on a Scope window; walk Z-order (`GW_HWNDNEXT`) until we leave Scope.
#[cfg(windows)]
fn resolve_and_save_macro_target_hwnd(app: &AppHandle) {
    unsafe {
        let mut cand = GetForegroundWindow();
        if cand.0.is_null() {
            return;
        }
        for _ in 0..40 {
            if !hwnd_is_scope_chrome(app, cand) {
                if let Some(t) = app.try_state::<MacroTargetHwnd>() {
                    if let Ok(mut g) = t.0.lock() {
                        *g = Some(cand.0 as isize);
                    }
                }
                return;
            }
            let Ok(next) = GetWindow(cand, GW_HWNDNEXT) else {
                break;
            };
            if next.0.is_null() || next.0 == cand.0 {
                break;
            }
            cand = next;
        }
    }
}

fn run_macro_hotkey_flow(app: &AppHandle, macro_id: String) {
    let app = app.clone();
    std::thread::spawn(move || {
        let _busy = MacroBusyGuard::begin(&app);
        let Some(m) = macro_by_id(&app, &macro_id) else {
            let payload = MacroFlowResult {
                macro_name: "(error)".into(),
                prompt_sent: String::new(),
                reply: format!(
                    "Macro `{macro_id}` was not found. Save macros again from the menu."
                ),
                capture_ok: false,
                capture_error: None,
                macro_mode: MacroMode::Read,
                edit_targets: None,
            };
            let _ = show_macro_result_window(&app, payload);
            return;
        };

        // Safety ceiling only: scroll capture stops when the view stops changing (or EOF). Increase if needed for very long docs.
        let max_slices = std::env::var("SCOPE_SCROLL_MAX_SLICES")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(80)
            .clamp(1, 200);

        #[cfg(windows)]
        let use_scroll_capture = m.scroll_capture;
        #[cfg(not(windows))]
        let use_scroll_capture = false;

        let slices_result: Result<Vec<(PathBuf, CaptureMeta)>, String> = if use_scroll_capture {
            scroll_capture::capture_scroll_slices(&app, max_slices)
        } else {
            capture_active_window_impl(&app).map(|t| vec![t])
        };

        emit_macro_busy(&app, true, Some(0.36), Some("prepare"));

        let (slices_opt, capture_error) = match slices_result {
            Ok(v) if !v.is_empty() => (Some(v), None),
            Ok(_) => (None, Some("Capture returned no slices.".into())),
            Err(e) => (None, Some(e)),
        };

        let capture_ok = slices_opt.is_some();
        let scroll_slice_count = slices_opt.as_ref().map(|s| s.len()).unwrap_or(0);

        // Multi-slice capture ends at the bottom of the document. Rewind before the AI call so the
        // user is not stuck at the last slice while waiting for the model.
        #[cfg(windows)]
        if use_scroll_capture && scroll_slice_count > 1 {
            emit_macro_busy(&app, true, Some(0.40), Some("rewind"));
            if let Err(e) =
                scroll_capture::rewind_to_first_slice_after_capture(&app, scroll_slice_count)
            {
                eprintln!("scope: rewind to first slice after capture: {e}");
            }
        }

        let (prompt_sent, reply, overlay_bundle_opt, _meta_opt, edit_targets_opt) = if let Some(
            ref slices,
        ) =
            slices_opt
        {
            let slice_count = slices.len();
            let (_path, meta) = &slices[0];
            let pipeline = match macro_pipeline::PreparedPipeline::prepare(&app, m.clone(), slices.clone())
            {
                Ok(p) => p,
                Err(e) => {
                    let payload = MacroFlowResult {
                        macro_name: m.name.clone(),
                        prompt_sent: String::new(),
                        reply: format!("Pipeline prepare failed: {e}"),
                        capture_ok: true,
                        capture_error: None,
                        macro_mode: m.mode,
                        edit_targets: None,
                    };
                    let _ = show_macro_result_window(&app, payload);
                    return;
                }
            };
            let prompt_sent = pipeline.prompt_log().to_string();
            emit_macro_busy(&app, true, Some(0.48), Some("prepare"));
            let use_mock_boxes = env_flag("SCOPE_MOCK_BOXES");
            if use_mock_boxes && mock_return_logging_enabled() {
                eprintln!("scope[pipeline]: mock mode — prompts prepared, skipping Gemini");
            }

            let raw = if use_mock_boxes {
                if m.mode == MacroMode::EditSuggestion {
                    (if slice_count == 1 {
                        serde_json::to_string(&ModelVisionResponse {
                            summary: "Mock edit — two suggestions on one slice (SCOPE_MOCK_BOXES).".into(),
                            anchors: vec![
                                ModelTextAnchor {
                                    label: "Test placeholder".into(),
                                    text: "[Replace this]".into(),
                                    slice_index: 0,
                                    recommendation: "Testing find/replace execute.".into(),
                                    find: "[Replace this]".into(),
                                    replace: "Line two".into(),
                                },
                                ModelTextAnchor {
                                    label: "Test placeholder 2".into(),
                                    text: "[Replace this 2]".into(),
                                    slice_index: 0,
                                    recommendation: "Second test find/replace.".into(),
                                    find: "[Replace this 2]".into(),
                                    replace: "Line six".into(),
                                },
                            ],
                            boxes: vec![
                                ModelBox {
                                    label: "Test placeholder".into(),
                                    x: 24,
                                    y: 24,
                                    w: meta.image_width.saturating_div(3).max(80),
                                    h: meta.image_height.saturating_div(4).max(60),
                                    slice_index: 0,
                                    recommendation: "Testing find/replace execute.".into(),
                                    find: "[Replace this]".into(),
                                    replace: "Line two".into(),
                                },
                                ModelBox {
                                    label: "Test placeholder 2".into(),
                                    x: 24,
                                    y: meta.image_height.saturating_sub(meta.image_height / 4).max(0),
                                    w: meta.image_width.saturating_sub(48).max(120),
                                    h: (meta.image_height / 5).max(40),
                                    slice_index: 0,
                                    recommendation: "Second test find/replace.".into(),
                                    find: "[Replace this 2]".into(),
                                    replace: "Line six".into(),
                                },
                            ],
                        })
                    } else {
                        // Test placement (0-indexed slice numbering):
                        //   • `[Replace this]`   → slice 1
                        //   • `[Replace this 2]` → slice 1
                        //   • `[Replace this 3]` → slice 3 (needs ≥4 slices)
                        // Anchors → Windows OCR resolves each `text` on the indicated PNG and draws a
                        // **tight box** around the actual word — same as the single-slice mock so
                        // highlights hug the text instead of sitting at arbitrary pixel offsets.
                        // Legacy `boxes` here are only a fallback (e.g., OCR misses or non-Windows).
                        let mut anchors = Vec::new();
                        let mut fallback_boxes = Vec::new();
                        if slice_count >= 2 {
                            anchors.push(ModelTextAnchor {
                                label: "Test placeholder".into(),
                                text: "[Replace this]".into(),
                                slice_index: 1,
                                recommendation: "Slice 1, first edit.".into(),
                                find: "[Replace this]".into(),
                                replace: "Line two".into(),
                            });
                            anchors.push(ModelTextAnchor {
                                label: "Test placeholder 2".into(),
                                text: "[Replace this 2]".into(),
                                slice_index: 1,
                                recommendation: "Slice 1, second edit.".into(),
                                find: "[Replace this 2]".into(),
                                replace: "Line six".into(),
                            });
                            fallback_boxes.push(ModelBox {
                                label: "Test placeholder".into(),
                                x: 24,
                                y: 24,
                                w: meta.image_width.saturating_div(3).max(80),
                                h: meta.image_height.saturating_div(4).max(60),
                                slice_index: 1,
                                recommendation: "Slice 1, first edit.".into(),
                                find: "[Replace this]".into(),
                                replace: "Line two".into(),
                            });
                            fallback_boxes.push(ModelBox {
                                label: "Test placeholder 2".into(),
                                x: 24,
                                y: meta.image_height.saturating_sub(meta.image_height / 4).max(0),
                                w: meta.image_width.saturating_sub(48).max(120),
                                h: (meta.image_height / 5).max(40),
                                slice_index: 1,
                                recommendation: "Slice 1, second edit.".into(),
                                find: "[Replace this 2]".into(),
                                replace: "Line six".into(),
                            });
                        }
                        if slice_count >= 4 {
                            anchors.push(ModelTextAnchor {
                                label: "Test placeholder 3".into(),
                                text: "[Replace this 3]".into(),
                                slice_index: 3,
                                recommendation: "Slice 3 (skip over slice 2) test.".into(),
                                find: "[Replace this 3]".into(),
                                replace: "bottom".into(),
                            });
                            fallback_boxes.push(ModelBox {
                                label: "Test placeholder 3".into(),
                                x: 24,
                                y: meta.image_height.saturating_sub(meta.image_height / 5).max(0),
                                w: meta.image_width.saturating_sub(48).max(120),
                                h: (meta.image_height / 6).max(36),
                                slice_index: 3,
                                recommendation: "Slice 3 (skip over slice 2) test.".into(),
                                find: "[Replace this 3]".into(),
                                replace: "bottom".into(),
                            });
                        }
                        serde_json::to_string(&ModelVisionResponse {
                            summary: format!(
                                "Mock edit — {slice_count} capture slice(s); two edits on slice 1, third on slice 3 (SCOPE_MOCK_BOXES)."
                            ),
                            anchors,
                            boxes: fallback_boxes,
                        })
                    })
                    .unwrap_or_else(|_| "{\"summary\":\"mock\"}".into())
                } else {
                    serde_json::to_string(&ModelVisionResponse {
                        summary: "Mock highlights (no API call). OCR path: set anchors; pixel boxes are legacy fallback.".into(),
                        anchors: vec![],
                        boxes: vec![
                            ModelBox {
                                label: "Top-left".into(),
                                x: 24,
                                y: 24,
                                w: meta.image_width.saturating_div(3).max(80),
                                h: meta.image_height.saturating_div(4).max(60),
                                slice_index: 0,
                                recommendation: String::new(),
                                find: String::new(),
                                replace: String::new(),
                            },
                            ModelBox {
                                label: "Bottom".into(),
                                x: 24,
                                y: meta.image_height.saturating_sub(meta.image_height / 4).max(0),
                                w: meta.image_width.saturating_sub(48).max(120),
                                h: (meta.image_height / 5).max(40),
                                slice_index: 0,
                                recommendation: String::new(),
                                find: String::new(),
                                replace: String::new(),
                            },
                        ],
                    })
                    .unwrap_or_else(|_| "{\"summary\":\"Mock highlights\",\"anchors\":[],\"boxes\":[]}".into())
                }
            } else {
                emit_macro_busy(&app, true, Some(0.55), Some("model"));
                let params = pipeline.ai_chat_params(Some("gemini".into()));
                match ai::chat(params) {
                    Ok(text) => text,
                    Err(e) => format!("Error: {e}"),
                }
            };

            emit_macro_busy(&app, true, Some(0.78), Some("highlights"));

            // Postprocess: sanitize fences, parse JSON, normalize anchors (OCR uses full-res `slices`).
            match macro_pipeline::postprocess_model_response(&raw, m.mode, slice_count) {
                Ok(postprocessed) => {
                    let mut parsed = postprocessed.parsed;
                    // Anchors must name text already on the capture — not prose from `summary`.
                    text_locate::retain_anchors_visible_on_slices(&slices, &mut parsed.anchors);
                    emit_macro_busy(&app, true, Some(0.88), Some("highlights"));
                    if mock_return_logging_enabled() {
                        if parsed.anchors.is_empty() {
                            eprintln!("scope[ai]: 0 anchors (summary: {})", parsed.summary.trim());
                        } else {
                            eprintln!(
                                "scope[ai]: {} anchor(s) (summary: {})",
                                parsed.anchors.len(),
                                parsed.summary.trim()
                            );
                            for (i, a) in parsed.anchors.iter().enumerate() {
                                eprintln!(
                                    "scope[ai]:   #{i} slice={} label={:?} text={:?} find={:?} → replace={:?}",
                                    a.slice_index, a.label, a.text, a.find, a.replace
                                );
                            }
                        }
                    }
                    let (step_metas, overlay_steps, step_slice_indices) =
                        resolve_highlight_boxes_for_slices(&slices, &parsed);
                    let reply = postprocessed.reply_text;
                    let meta_first = step_metas.first().cloned();
                    let edit_targets_opt = if m.mode == MacroMode::EditSuggestion {
                        Some(
                            parsed
                                .anchors
                                .iter()
                                .map(|a| EditTargetSummary {
                                    label: a.label.clone(),
                                    anchor_text: a.text.clone(),
                                    recommendation: a.recommendation.clone(),
                                    find: a.find.clone(),
                                    replace: a.replace.clone(),
                                })
                                .collect(),
                        )
                    } else {
                        None
                    };
                    (
                        prompt_sent,
                        reply,
                        Some((step_metas, overlay_steps, step_slice_indices)),
                        meta_first.or_else(|| Some(meta.clone())),
                        edit_targets_opt,
                    )
                }
                Err(parse_err) => {
                    if mock_return_logging_enabled() {
                        let sanitized = macro_pipeline::sanitize_model_text(&raw);
                        eprintln!(
                            "scope[ai]: postprocess failed ({parse_err}); sanitized response:\n{sanitized}"
                        );
                    }
                    (prompt_sent, raw, None, Some(meta.clone()), None)
                }
            }
            // `pipeline` dropped here — temp model-prepared images cleaned up.
        } else {
            let err = capture_error
                .clone()
                .unwrap_or_else(|| "capture failed".to_string());
            (
                format!("(AI not called — no PNG.) {err}"),
                format!("Capture failed: {err}"),
                None,
                None,
                None,
            )
        };

        let payload = MacroFlowResult {
            macro_name: m.name.clone(),
            prompt_sent,
            reply,
            capture_ok,
            capture_error,
            macro_mode: m.mode,
            edit_targets: edit_targets_opt,
        };

        let overlay_has_boxes = overlay_bundle_opt
            .as_ref()
            .map(|(_, steps, _)| overlay_step_box_count(steps) > 0)
            .unwrap_or(false);
        let skip_macro_panel = m.mode == MacroMode::EditSuggestion;

        if !skip_macro_panel {
            if let Err(e) = show_macro_result_window(&app, payload.clone()) {
                eprintln!("scope: macro result window: {e}");
                let _ = app.emit_to(
                    "main",
                    "scope:macro-flow-window-error",
                    format!("Could not open result window: {e}"),
                );
            }
        }

        // Overlay: dismiss leftover runs unless we drew new highlights this run.
        if let Some((step_metas, steps, step_slice_indices)) = &overlay_bundle_opt {
            let total = overlay_step_box_count(steps);
            if total == 0 || step_metas.is_empty() {
                overlay_dismiss_impl(&app);
            } else {
                let total_slices_u32: u32 = scroll_slice_count.try_into().unwrap_or(u32::MAX);

                // Rewind to slice 0 already ran right after capture (before the AI call). Scroll down
                // to the first step's slice so we always approach the target from above (last slice may
                // be partial → up-only math is unreliable).
                #[cfg(not(windows))]
                let viewport_slice: u32 = 0;
                #[cfg(windows)]
                let mut viewport_slice: u32 = 0;
                #[cfg(windows)]
                if m.scroll_capture && scroll_slice_count > 1 {
                    let log_nav = mock_return_logging_enabled();
                    if log_nav {
                        eprintln!(
                            "scope[nav]: capture done, {scroll_slice_count} slices; step slice plan = {step_slice_indices:?}"
                        );
                    }
                    let target_first = step_slice_indices.first().copied().unwrap_or(0);
                    if target_first > 0 {
                        if log_nav {
                            eprintln!(
                                "scope[nav]: scrolling to first step slice {target_first} from slice 0"
                            );
                        }
                        let wheel_hwnd = app
                            .try_state::<MacroTargetHwnd>()
                            .and_then(|t| t.0.lock().ok().and_then(|g| *g));
                        match scroll_to_target_slice(&app, viewport_slice, target_first, wheel_hwnd)
                        {
                            Ok(v) => viewport_slice = v,
                            Err(e) => eprintln!("scope: scroll to first step slice: {e}"),
                        }
                    } else if log_nav {
                        eprintln!("scope[nav]: first step is on slice 0, no extra scroll needed");
                    }
                    // `scroll_to_target_slice` already settled the view; no extra sleep needed
                    // before we show the overlay.
                }

                let overlay_interactive = m.mode == MacroMode::EditSuggestion
                    && steps.iter().flatten().any(|b| !b.find.trim().is_empty());

                overlay_begin_session(
                    &app,
                    step_metas.clone(),
                    step_slice_indices.clone(),
                    steps.clone(),
                    overlay_interactive,
                    total_slices_u32,
                    viewport_slice,
                );

                let meta0 = &step_metas[0];
                let boxes0 = &steps[0];

                match show_overlay_window(&app, meta0, overlay_interactive) {
                    Ok((_, just_created)) => {
                        if let Err(e) = emit_overlay_boxes(&app, meta0, boxes0, overlay_interactive)
                        {
                            eprintln!("scope: overlay emit: {e}");
                        }
                        if just_created {
                            std::thread::sleep(Duration::from_millis(350));
                            if let Err(e) =
                                emit_overlay_boxes(&app, meta0, boxes0, overlay_interactive)
                            {
                                eprintln!("scope: overlay emit (retry): {e}");
                            }
                        }
                    }
                    Err(e) => eprintln!("scope: overlay window: {e}"),
                }
            }
        } else {
            overlay_dismiss_impl(&app);
        }

        if skip_macro_panel {
            if let Some(w) = app.get_webview_window(MACRO_RESULT_LABEL) {
                let _ = w.hide();
            }
            if let Some(ref err) = payload.capture_error {
                let _ = app.emit_to(
                    "main",
                    "scope:macro-flow-window-error",
                    format!("Macro: {err}"),
                );
            } else if !payload.capture_ok {
                let _ = app.emit_to(
                    "main",
                    "scope:macro-flow-window-error",
                    format!("Macro: {}", payload.reply),
                );
            } else {
                let missing_boxes = overlay_bundle_opt
                    .as_ref()
                    .map(|(_, st, _)| overlay_step_box_count(st) == 0)
                    .unwrap_or(true);
                if missing_boxes {
                    let _ = app.emit_to(
                        "main",
                        "scope:macro-flow-window-error",
                        format!("Macro: {}", payload.reply),
                    );
                }
            }
        } else if m.mode == MacroMode::Read && overlay_has_boxes {
            focus_macro_result_window(&app);
        }
    });
}

/// Capture folder path for Help (generic notation: `%LOCALAPPDATA%\…` on Windows, `~/…` on Unix).
#[tauri::command]
fn get_captures_dir(app: tauri::AppHandle) -> Result<String, String> {
    let path = captures_dir(&app)?;
    path.to_str()
        .ok_or_else(|| "captures path is not valid UTF-8".to_string())
        .map(|_| path_for_help_display(&path))
}

fn capture_primary_display_impl(app: &AppHandle) -> Result<PathBuf, String> {
    let screens = Screen::all().map_err(|e| e.to_string())?;
    let screen = screens
        .iter()
        .find(|s| s.display_info.is_primary)
        .or_else(|| screens.first())
        .ok_or_else(|| "no displays found".to_string())?;

    let image = screen.capture().map_err(|e| e.to_string())?;

    let dir = captures_dir(app)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let path = dir.join(format!("capture-{ms}.png"));
    image.save(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Saves a PNG of the **primary** display under app local data (`captures/`).
#[tauri::command]
fn capture_primary_display(app: tauri::AppHandle) -> Result<(), String> {
    capture_primary_display_impl(&app).map(|_| ())
}

#[tauri::command]
fn load_macros(app: tauri::AppHandle) -> Result<Vec<MacroDef>, String> {
    load_macros_impl(&app)
}

#[tauri::command]
fn hide_macro_result_window(app: tauri::AppHandle) -> Result<(), String> {
    let Some(w) = app.get_webview_window(MACRO_RESULT_LABEL) else {
        return Ok(());
    };
    w.hide().map_err(|e| e.to_string())
}

/// Tear down webviews on the main thread, then exit (avoids WebView2 window-class warnings on Windows).
fn graceful_quit(app: &AppHandle) {
    overlay_dismiss_impl(app);
    for label in [OVERLAY_LABEL, MACRO_RESULT_LABEL, "main"] {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.close();
        }
    }
    app.exit(0);
}

/// Exit the Scope process (Settings → Quit).
#[tauri::command]
fn quit_app(app: tauri::AppHandle) {
    let fallback = app.clone();
    let main = app.clone();
    if let Err(e) = app.run_on_main_thread(move || graceful_quit(&main)) {
        eprintln!("scope: quit on main thread failed ({e}); exiting anyway");
        fallback.exit(0);
    }
}

/// One-shot chat completion (non-streaming). Keys and default provider come from `src-tauri/.env`.
#[tauri::command]
fn ai_chat(params: AiChatParams) -> Result<String, String> {
    ai::chat(params)
}

/// Mint a **one-shot** write token after an explicit Approve click. Required before any future scroll/click/type automation.
#[tauri::command]
fn mint_automation_approval(
    gate: tauri::State<'_, automation::WriteApprovalGate>,
) -> Result<WriteApprovalIssued, String> {
    gate.mint()
}

#[tauri::command]
fn revoke_automation_approval(gate: tauri::State<'_, automation::WriteApprovalGate>) {
    gate.revoke();
}

/// Validates and consumes the token (single use). `readCaptureOnly` is a no-op gate for symmetry.
#[tauri::command]
fn consume_automation_approval(
    gate: tauri::State<'_, automation::WriteApprovalGate>,
    token: String,
    action: AutomationActionKind,
) -> Result<(), String> {
    gate.try_consume(&token, action)
}

/// Map model box pixel coords to screen pixel rect (same math as the overlay WebView placement).
fn overlay_box_screen_rect(meta: &CaptureMeta, b: &ModelBox) -> (i32, i32, u32, u32) {
    let iw = meta.image_width.max(1) as f64;
    let ih = meta.image_height.max(1) as f64;
    let sx = meta.width as f64 / iw;
    let sy = meta.height as f64 / ih;
    let left = meta.left + ((b.x as f64) * sx).round() as i32;
    let top = meta.top + ((b.y as f64) * sy).round() as i32;
    let w = ((b.w as f64) * sx).round().max(1.0) as u32;
    let h = ((b.h as f64) * sy).round().max(1.0) as u32;
    (left, top, w, h)
}

/// Click point inside the highlight (screen px). Default is **LTR start** (slight inset from the
/// left edge) so the caret is **before** the text to replace; `Shift+→` then extends over `find`.
/// Use `SCOPE_EDIT_ANCHOR=center` only if you know the box aligns better that way (often mis-selects).
fn overlay_box_click_point(meta: &CaptureMeta, b: &ModelBox) -> (i32, i32) {
    let iw = meta.image_width.max(1) as f64;
    let ih = meta.image_height.max(1) as f64;
    let sx = meta.width as f64 / iw;
    let sy = meta.height as f64 / ih;

    let mode = std::env::var("SCOPE_EDIT_ANCHOR")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    let use_center = matches!(mode.as_str(), "center" | "middle");

    let (ax, ay) = if use_center {
        (
            b.x as f64 + (b.w as f64) * 0.5,
            b.y as f64 + (b.h as f64) * 0.5,
        )
    } else {
        let inset = (b.w as f64 * 0.1).clamp(2.0, 16.0);
        (b.x as f64 + inset, b.y as f64 + (b.h as f64) * 0.5)
    };

    let screen_x = meta.left + (ax * sx).round() as i32;
    let screen_y = meta.top + (ay * sy).round() as i32;
    (screen_x, screen_y)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EditExecuteDone {
    box_id: u32,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn resolve_overlay_box_for_execute(
    app: &AppHandle,
    box_id: u32,
) -> Result<(CaptureMeta, ModelBox), String> {
    let nav = app
        .try_state::<OverlayNavigator>()
        .ok_or_else(|| "Internal: overlay state missing.".to_string())?;
    let g = nav
        .0
        .lock()
        .map_err(|_| "overlay lock poisoned".to_string())?;
    let sess = g.session.as_ref().ok_or_else(|| {
        "No overlay session — run the macro again so highlights match this capture.".to_string()
    })?;
    if sess.current >= sess.steps.len() {
        return Err("Overlay step is out of date — run the macro again.".into());
    }
    let boxes = &sess.steps[sess.current];
    let b = boxes
        .get(box_id as usize)
        .ok_or_else(|| {
            format!("Unknown highlight (id {box_id}) — dismiss the overlay and re-run the macro.")
        })?
        .clone();
    Ok((sess.step_metas[sess.current].clone(), b))
}

/// Drop one edit suggestion from the overlay without changing the document (user declined).
#[tauri::command]
fn deny_overlay_suggestion(
    app: AppHandle,
    _macro_target: tauri::State<'_, MacroTargetHwnd>,
    box_id: u32,
) -> Result<(), String> {
    let (step_empty, meta, remaining, interactive) = {
        let nav = app
            .try_state::<OverlayNavigator>()
            .ok_or_else(|| "Internal: overlay state missing.".to_string())?;
        let mut g = nav
            .0
            .lock()
            .map_err(|_| "overlay lock poisoned".to_string())?;
        let sess = g.session.as_mut().ok_or_else(|| {
            "No overlay session — run the macro again so highlights match this capture.".to_string()
        })?;
        if sess.current >= sess.steps.len() {
            return Err("Overlay step is out of date — run the macro again.".into());
        }
        let step = &mut sess.steps[sess.current];
        let bi = box_id as usize;
        if bi >= step.len() {
            return Err(format!(
                "Unknown highlight (id {box_id}) — dismiss the overlay and re-run the macro."
            ));
        }
        step.remove(bi);
        let step_empty = step.is_empty();
        let meta = sess.step_metas[sess.current].clone();
        let remaining = step.clone();
        let interactive = sess.interactive;
        (step_empty, meta, remaining, interactive)
    };

    if step_empty {
        overlay_shift_enter(&app);
        #[cfg(windows)]
        refocus_macro_document(&_macro_target);
        return Ok(());
    }

    emit_overlay_boxes(&app, &meta, &remaining, interactive).map_err(|e| e.to_string())?;
    Ok(())
}

/// Run one **suggestion**: resolve the highlight from the cached overlay session, then (on a worker
/// thread) focus the document, click the stored anchor, **delete** the selected `find` span, and
/// **insert** `replace`. Invoke only passes **`boxId`**; completion is **`scope:edit-execute-done`**.
#[tauri::command]
fn execute_find_replace(
    app: AppHandle,
    macro_target: State<'_, MacroTargetHwnd>,
    box_id: u32,
) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = (&app, &macro_target, box_id);
        return Err("Find/replace execute is only available on Windows.".into());
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        let hwnd_isize = macro_target
            .0
            .lock()
            .map_err(|_| "macro target HWND lock poisoned".to_string())?
            .ok_or_else(|| {
                "No saved target window. Press the macro hotkey while the document (e.g. Google Doc) is focused."
                    .to_string()
            })?;
        let hwnd_raw = hwnd_isize;

        let (meta, highlighted) = resolve_overlay_box_for_execute(&app, box_id)?;
        if highlighted.find.trim().is_empty() {
            return Err("Nothing to find for this highlight — refresh the overlay.".into());
        }

        let (bl, bt, bw, bh) = overlay_box_screen_rect(&meta, &highlighted);
        let (cx, cy) = overlay_box_click_point(&meta, &highlighted);
        let pad: i32 = std::env::var("SCOPE_EDIT_CLICK_PADDING_PX")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(12);
        automation::click_allowed_in_overlay_rect(cx, cy, bl, bt, bw, bh, pad)?;

        let find = highlighted.find.clone();
        let replace = highlighted.replace.clone();
        let app = app.clone();

        find_replace_exec::edit_debug_line(format!(
            "execute_find_replace: box_id={box_id} click=({cx},{cy}) rect=({bl},{bt})+({bw}x{bh}) spawning worker"
        ));

        // The overlay webview is always-on-top over the capture region; SendInput clicks otherwise hit
        // the overlay instead of the document. Hide it until automation finishes.
        if let Some(overlay) = app.get_webview_window(OVERLAY_LABEL) {
            let _ = overlay.hide();
            find_replace_exec::edit_debug_line(
                "overlay window hidden so mouse/keyboard target the document under it",
            );
        }
        let hide_settle_ms: u64 = std::env::var("SCOPE_EDIT_AFTER_OVERLAY_HIDE_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(100);
        std::thread::sleep(std::time::Duration::from_millis(hide_settle_ms));

        std::thread::spawn(move || {
            find_replace_exec::edit_debug_line(format!(
                "worker START box_id={box_id} thread={:?}",
                std::thread::current().id()
            ));
            let hwnd = HWND(hwnd_raw as *mut _);
            let result =
                find_replace_exec::execute_overlay_suggestion(hwnd, cx, cy, &find, &replace);

            // Paste can sit in a pending frame until Chrome has foreground time to composite.
            // Refocus the document and wait so the update isn't stuck until the next key (e.g. Shift+Enter).
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
            let doc_repaint_ms: u64 = std::env::var("SCOPE_EDIT_DOC_REPAINT_MS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(280);
            std::thread::sleep(std::time::Duration::from_millis(doc_repaint_ms));
            find_replace_exec::edit_debug_line(format!(
                "SetForegroundWindow(doc) + doc_repaint_ms={doc_repaint_ms} before emit"
            ));

            let (ok, error) = match result {
                Ok(()) => (true, None),
                Err(e) => (false, Some(e)),
            };
            find_replace_exec::edit_debug_line(format!(
                "worker END box_id={box_id} ok={ok} err={error:?}"
            ));
            let done = EditExecuteDone { box_id, ok, error };
            if let Err(e) = app.emit_to(OVERLAY_LABEL, "scope:edit-execute-done", done.clone()) {
                eprintln!("scope: edit-execute-done emit failed: {e}");
            } else {
                find_replace_exec::edit_debug_line(format!(
                    "emit scope:edit-execute-done box_id={box_id} ok={}",
                    done.ok
                ));
            }

            // Extra window before raising the always-on-top overlay (reduces races with compositing).
            let before_show_ms: u64 = std::env::var("SCOPE_EDIT_BEFORE_OVERLAY_SHOW_MS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(360);
            std::thread::sleep(std::time::Duration::from_millis(before_show_ms));
            find_replace_exec::edit_debug_line(format!("slept before_show_ms={before_show_ms}"));

            // Showing the overlay steals focus from Chrome; give the doc one more foreground slice
            // so pasted text is painted (otherwise it may appear only after the next keystroke).
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
            let pre_show_doc_ms: u64 = std::env::var("SCOPE_EDIT_PRE_OVERLAY_SHOW_DOC_MS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(120);
            std::thread::sleep(std::time::Duration::from_millis(pre_show_doc_ms));
            find_replace_exec::edit_debug_line(format!(
                "SetForegroundWindow(doc) + pre_show_doc_ms={pre_show_doc_ms} before overlay.show"
            ));

            let app_for_post = app.clone();
            let app_for_cb = app.clone();
            if let Err(e) = app_for_post.run_on_main_thread(move || {
                post_edit_execute_overlay_ui(&app_for_cb, hwnd_raw, box_id, ok);
            }) {
                eprintln!("scope: post-edit overlay UI: {e}");
            } else {
                find_replace_exec::edit_debug_line(
                    "post_edit_execute_overlay_ui scheduled on main thread",
                );
            }
        });

        Ok(())
    }
}

#[tauri::command]
fn save_macros(app: tauri::AppHandle, mut macros: Vec<MacroDef>) -> Result<(), String> {
    canonicalize_macro_shortcuts(&mut macros);
    validate_macros_for_save(&macros)?;
    let dir = scope_dir(&app)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = macros_path(&app)?;
    let body = MacrosFile { macros };
    let json = serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| e.to_string())?;
    sync_macro_shortcuts(&app)?;
    Ok(())
}

#[cfg(test)]
mod overlay_slice_tests {
    use super::*;

    fn cm(left: i32) -> CaptureMeta {
        CaptureMeta {
            left,
            top: 0,
            width: 400,
            height: 600,
            image_width: 400,
            image_height: 600,
        }
    }

    fn mock_box(slice_index: u32, label: &str) -> ModelBox {
        ModelBox {
            label: label.into(),
            x: 8,
            y: 8,
            w: 40,
            h: 24,
            slice_index,
            recommendation: String::new(),
            find: String::new(),
            replace: String::new(),
        }
    }

    fn three_slices() -> Vec<(PathBuf, CaptureMeta)> {
        vec![
            (PathBuf::from("slice0.png"), cm(10)),
            (PathBuf::from("slice1.png"), cm(110)),
            (PathBuf::from("slice2.png"), cm(210)),
        ]
    }

    #[test]
    fn group_legacy_boxes_one_step_per_non_empty_slice() {
        let slices = three_slices();
        let parsed = ModelVisionResponse {
            summary: String::new(),
            anchors: vec![],
            boxes: vec![mock_box(0, "a"), mock_box(1, "b"), mock_box(2, "c")],
        };
        let (metas, steps, indices) = group_legacy_boxes_by_slice(&slices, &parsed);
        assert_eq!(metas.len(), 3);
        assert_eq!(steps.len(), 3);
        assert_eq!(indices, vec![0, 1, 2]);
        assert_eq!(overlay_step_box_count(&steps), 3);
        assert_eq!(metas[0].left, 10);
        assert_eq!(metas[1].left, 110);
        assert_eq!(metas[2].left, 210);
        assert_eq!(steps[0][0].label, "a");
        assert_eq!(steps[1][0].label, "b");
        assert_eq!(steps[2][0].slice_index, 2);
    }

    #[test]
    fn group_legacy_routes_oversized_slice_index_into_last_bucket() {
        let slices = three_slices();
        let parsed = ModelVisionResponse {
            summary: String::new(),
            anchors: vec![],
            boxes: vec![mock_box(99, "far")],
        };
        let (metas, steps, indices) = group_legacy_boxes_by_slice(&slices, &parsed);
        assert_eq!(steps.len(), 1);
        assert_eq!(metas[0].left, 210);
        assert_eq!(indices, vec![2]);
        assert_eq!(steps[0][0].label, "far");
        // Normalized so the box agrees with the bucket it landed in.
        assert_eq!(steps[0][0].slice_index, 2);
    }

    #[test]
    fn resolve_multi_slice_legacy_boxes_produces_per_slice_steps() {
        let slices = three_slices();
        let parsed = ModelVisionResponse {
            summary: "mock scroll".into(),
            anchors: vec![],
            boxes: vec![mock_box(0, "s0"), mock_box(1, "s1"), mock_box(2, "s2")],
        };
        let (metas, steps, indices) = resolve_highlight_boxes_for_slices(&slices, &parsed);
        assert_eq!(metas.len(), 3);
        assert_eq!(steps.len(), 3);
        assert_eq!(indices, vec![0, 1, 2]);
        assert_eq!(overlay_step_box_count(&steps), 3);
    }

    #[test]
    fn resolve_skipped_slice_returns_correct_indices() {
        // Boxes only on slice 0 and slice 2 → two steps with indices [0, 2].
        let slices = three_slices();
        let parsed = ModelVisionResponse {
            summary: String::new(),
            anchors: vec![],
            boxes: vec![mock_box(0, "top"), mock_box(2, "bottom")],
        };
        let (_, steps, indices) = resolve_highlight_boxes_for_slices(&slices, &parsed);
        assert_eq!(steps.len(), 2);
        assert_eq!(indices, vec![0, 2]);
    }

    fn four_slices() -> Vec<(PathBuf, CaptureMeta)> {
        vec![
            (PathBuf::from("slice0.png"), cm(10)),
            (PathBuf::from("slice1.png"), cm(110)),
            (PathBuf::from("slice2.png"), cm(210)),
            (PathBuf::from("slice3.png"), cm(310)),
        ]
    }

    /// Mirrors the multi-slice `SCOPE_MOCK_BOXES` mock layout (two edits on slice 1, third on slice 3).
    /// Grouping must produce step 0 = slice 1 (two boxes) and step 1 = slice 3 (one box).
    #[test]
    fn mock_layout_two_on_slice_1_third_on_slice_3_groups_into_two_steps() {
        let slices = four_slices();
        let parsed = ModelVisionResponse {
            summary: String::new(),
            anchors: vec![],
            boxes: vec![
                mock_box(1, "[Replace this]"),
                mock_box(1, "[Replace this 2]"),
                mock_box(3, "[Replace this 3]"),
            ],
        };
        let (metas, steps, indices) = resolve_highlight_boxes_for_slices(&slices, &parsed);
        assert_eq!(indices, vec![1, 3]);
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].len(), 2);
        assert_eq!(steps[1].len(), 1);
        assert_eq!(metas[0].left, 110);
        assert_eq!(metas[1].left, 310);
    }

    /// Initial navigation for the mock layout: rewind to slice 0 then scroll down to slice 1.
    /// Stepping further: from slice 1 to slice 3 (down 2 strides).
    #[test]
    fn mock_layout_navigation_plan_matches_expected_strides() {
        // After rewind, viewport = 0; first step target = 1.
        assert_eq!(super::slice_navigation_plan(0, 1), (0, 1));
        // After completing slice 1's edits, advance to slice 3.
        assert_eq!(super::slice_navigation_plan(1, 3), (0, 2));
    }

    #[test]
    fn resolve_does_not_fall_back_to_legacy_boxes_when_anchors_are_present() {
        let slices = four_slices();
        let parsed = ModelVisionResponse {
            summary: String::new(),
            anchors: vec![ModelTextAnchor {
                label: "Foo".into(),
                text: "Foo".into(),
                slice_index: 1,
                recommendation: String::new(),
                find: String::new(),
                replace: String::new(),
            }],
            boxes: vec![mock_box(1, "fallback")],
        };
        let (_, steps, indices) = resolve_highlight_boxes_for_slices(&slices, &parsed);
        assert!(indices.is_empty());
        assert!(steps.is_empty());
    }

    #[test]
    fn anchor_probe_order_prefers_model_slice_index() {
        assert_eq!(super::anchor_probe_slice_indices(4, 2), vec![2, 0, 1, 3]);
        assert_eq!(super::anchor_probe_slice_indices(3, 0), vec![0, 1, 2]);
    }

    #[test]
    fn anchor_probe_out_of_range_hint_scans_in_order() {
        assert_eq!(super::anchor_probe_slice_indices(3, 99), vec![0, 1, 2]);
    }

    #[test]
    fn anchor_probe_no_slices() {
        assert!(super::anchor_probe_slice_indices(0, 0).is_empty());
    }

    #[test]
    fn slice_nav_same_slice_is_noop() {
        assert_eq!(super::slice_navigation_plan(0, 0), (0, 0));
        assert_eq!(super::slice_navigation_plan(3, 3), (0, 0));
    }

    #[test]
    fn slice_nav_downward_uses_delta_only() {
        assert_eq!(super::slice_navigation_plan(0, 2), (0, 2));
        assert_eq!(super::slice_navigation_plan(1, 4), (0, 3));
    }

    #[test]
    fn slice_nav_upward_rewinds_then_descends_with_safety_stride() {
        // Going up: rewind by (current + 1) for safety (doc clamps at top), then descend `target`.
        assert_eq!(super::slice_navigation_plan(3, 1), (4, 1));
        assert_eq!(super::slice_navigation_plan(2, 0), (3, 0));
    }

    #[test]
    fn macro_flow_reply_empty_summary_uses_anchor_recommendations() {
        let parsed = ModelVisionResponse {
            summary: "   ".into(),
            anchors: vec![ModelTextAnchor {
                label: "a".into(),
                text: "x".into(),
                slice_index: 0,
                recommendation: "Chrome and VS Code are visible in the dock.".into(),
                find: String::new(),
                replace: String::new(),
            }],
            boxes: vec![],
        };
        assert_eq!(
            macro_pipeline::macro_flow_reply_text(&parsed, 1),
            "Chrome and VS Code are visible in the dock."
        );
    }

    #[test]
    fn macro_flow_reply_appends_recommendation_when_not_in_summary() {
        let parsed = ModelVisionResponse {
            summary: "Two apps stand out.".into(),
            anchors: vec![ModelTextAnchor {
                label: "a".into(),
                text: "x".into(),
                slice_index: 0,
                recommendation: "Details about onboarding.".into(),
                find: String::new(),
                replace: String::new(),
            }],
            boxes: vec![],
        };
        let r = macro_pipeline::macro_flow_reply_text(&parsed, 1);
        assert!(r.starts_with("Two apps stand out."));
        assert!(r.contains("Details about onboarding."));
    }

    #[test]
    fn shortcut_normalize_accepts_spaces_and_capitals() {
        assert_eq!(
            super::shortcut_key_normalize(" Ctrl + Shift + M "),
            "ctrl+shift+m"
        );
    }

    #[test]
    fn validate_macros_accepts_spaced_capitalized_shortcuts() {
        let macros = vec![MacroDef {
            id: "x".into(),
            name: "x".into(),
            trigger: String::new(),
            description: String::new(),
            shortcut: " Ctrl + Shift + M ".into(),
            mode: MacroMode::Read,
            scroll_capture: false,
        }];
        assert!(super::validate_macros_for_save(&macros).is_ok());
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    load_dotenv();

    tauri::Builder::default()
        .manage(OverlayNavigator::default())
        .manage(automation::WriteApprovalGate::default())
        .manage(MacroTargetHwnd::default())
        .setup(|app| {
            prune_captures_older_than_week(app.handle());
            let window = app
                .get_webview_window("main")
                .expect("main window must exist");
            let _ = place_scope_host_window(&window);

            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                use tauri_plugin_global_shortcut::Builder;
                let plugin = Builder::new().build();
                if let Err(e) = app.handle().plugin(plugin) {
                    eprintln!("scope: global shortcut plugin failed: {e}");
                } else if let Err(e) = sync_macro_shortcuts(app.handle()) {
                    eprintln!("scope: macro hotkeys: {e}");
                }
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ai_chat,
            apply_macro_hotkeys,
            capture_primary_display,
            consume_automation_approval,
            deny_overlay_suggestion,
            execute_find_replace,
            get_captures_dir,
            hide_macro_result_window,
            quit_app,
            load_macros,
            mint_automation_approval,
            revoke_automation_approval,
            save_macros,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
