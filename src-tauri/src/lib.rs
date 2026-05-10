mod ai;
mod macro_prompt;
mod text_locate;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use screenshots::Screen;
#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::{
            BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC,
            DeleteObject, GetDIBits, GetWindowDC, ReleaseDC, SelectObject, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, RGBQUAD, SRCCOPY,
        },
        UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow},
    },
};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use ai::types::AiChatParams;

fn load_dotenv() {
    let path = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/.env"));
    let _ = dotenvy::from_path(&path);
    let _ = dotenvy::dotenv();
}

/// Main chrome width (Help / Menu sheets stay this size).
const OVERLAY_WIDTH: u32 = 340;

/// Wide macro result UI lives in a separate `macro-result` webview (screen top-right).
const MACRO_RESULT_LABEL: &str = "macro-result";
const MACRO_RESULT_WIDTH: u32 = 640;
const MACRO_RESULT_HEIGHT: u32 = 300;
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
#[derive(Clone)]
struct OverlayStepSession {
    meta: CaptureMeta,
    steps: Vec<Vec<ModelBox>>,
    current: usize,
}

#[derive(Default)]
struct OverlayNavigatorInner {
    session: Option<OverlayStepSession>,
}

#[derive(Default)]
struct OverlayNavigator(Mutex<OverlayNavigatorInner>);
/// Fixed vertical size: room for toolbar + orb + padding (must match `tauri.conf.json` window height).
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

fn scope_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?;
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
}

/// Text the model wants highlighted; we locate it with Windows OCR when possible.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTextAnchor {
    pub label: String,
    /// Substring that should appear verbatim (or very close) in visible UI / OCR.
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelVisionResponse {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub anchors: Vec<ModelTextAnchor>,
    #[serde(default)]
    /// Legacy: model-supplied pixel boxes; used only when `anchors` resolve to nothing.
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
        ) {
            Ok(v) if !v.is_empty() => return v,
            Ok(_) => eprintln!("scope: OCR anchors: no matches"),
            Err(e) => eprintln!("scope: OCR anchors: {e}"),
        }
    }
    parsed.boxes.clone()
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

#[cfg(windows)]
fn capture_rect_png(app: &AppHandle, left: i32, top: i32, width: u32, height: u32) -> Result<(PathBuf, CaptureMeta), String> {
    if width == 0 || height == 0 {
        return Err("capture rect is empty".to_string());
    }

    unsafe {
        // Screen DC for the target window area.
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

        // Restore selection ASAP
        let _ = SelectObject(hdc_mem, old);

        if ok.is_err() {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
            return Err("BitBlt failed".to_string());
        }

        // Prepare BITMAPINFO for 32bpp BGRA
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative height => top-down DIB (no vertical flip)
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

        // Cleanup GDI objects/DCs
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(None, hdc_screen);

        if lines == 0 {
            return Err("GetDIBits failed".to_string());
        }

        // Convert BGRA -> RGBA in place
        for px in buf.chunks_exact_mut(4) {
            let b = px[0];
            let r = px[2];
            px[0] = r;
            px[2] = b;
            px[3] = 255;
        }

        let dir = captures_dir(app)?;
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis();
        let path = dir.join(format!("capture-active-{ms}.png"));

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
        let s = m.shortcut.trim();
        if s.is_empty() {
            continue;
        }
        if !seen.insert(s.to_string()) {
            return Err(format!("Duplicate hotkey: `{s}` (only one macro per shortcut)."));
        }
        if shortcut_key_normalize(s) == shortcut_key_normalize(OVERLAY_STEP_SHORTCUT) {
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
            std::thread::spawn(move || overlay_shift_enter(&app));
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

    let macros = load_macros_impl(app).unwrap_or_else(|_| default_macros());
    for m in macros {
        let chord = m.shortcut.trim().to_string();
        if chord.is_empty() {
            continue;
        }
        let id = m.id.clone();
        gs.on_shortcut(chord.as_str(), move |app, _, ev| {
            if ev.state == ShortcutState::Pressed {
                let _ = app.emit_to("main", "scope:macro-hotkey-pressed", true);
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
fn apply_macro_hotkeys(app: tauri::AppHandle, macros: Vec<MacroDef>) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

    validate_macros_for_save(&macros)?;

    let gs = app.global_shortcut();
    gs.unregister_all()
        .map_err(|e| format!("unregister shortcuts: {e}"))?;

    for m in macros {
        let chord = m.shortcut.trim().to_string();
        if chord.is_empty() {
            continue;
        }
        let id = m.id.clone();
        gs.on_shortcut(chord.as_str(), move |app, _, ev| {
            if ev.state == ShortcutState::Pressed {
                let _ = app.emit_to("main", "scope:macro-hotkey-pressed", true);
                run_macro_hotkey_flow(app, id.clone());
            }
        })
        .map_err(|e| format!("register `{chord}`: {e}"))?;
    }

    register_overlay_step_shortcut(&app)?;
    Ok(())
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

/// Returns `(window, just_created)`. On first creation, waits for WebView2 + React `listen` to attach
/// (StrictMode unmount/remount can drop the first listener; macro-result uses a similar delay).
fn show_overlay_window(app: &AppHandle, meta: &CaptureMeta) -> Result<(WebviewWindow, bool), String> {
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
        .set_ignore_cursor_events(true)
        .map_err(|e| e.to_string())?;

    if just_created {
        window.show().map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(450));
    } else {
        window.show().map_err(|e| e.to_string())?;
    }
    Ok((window, just_created))
}

fn emit_overlay_boxes(app: &AppHandle, meta: &CaptureMeta, boxes: &[ModelBox]) -> Result<(), String> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    #[derive(Clone)]
    struct OverlayPayload<'a> {
        image_width: u32,
        image_height: u32,
        boxes: &'a [ModelBox],
    }
    let payload = OverlayPayload {
        image_width: meta.image_width,
        image_height: meta.image_height,
        boxes,
    };
    app.emit_to(OVERLAY_LABEL, "scope:overlay-boxes", payload)
        .map_err(|e| e.to_string())
}

fn overlay_dismiss_impl(app: &AppHandle) {
    let mut meta_opt = None;
    if let Some(nav) = app.try_state::<OverlayNavigator>() {
        if let Ok(mut g) = nav.0.lock() {
            meta_opt = g.session.as_ref().map(|s| s.meta.clone());
            g.session = None;
        }
    }
    if let Some(ref m) = meta_opt {
        let _ = emit_overlay_boxes(app, m, &[]);
    }
    if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
        let _ = w.hide();
    }
}

fn overlay_begin_session(app: &AppHandle, meta: &CaptureMeta, steps: Vec<Vec<ModelBox>>) {
    let Some(nav) = app.try_state::<OverlayNavigator>() else {
        return;
    };
    let Ok(mut g) = nav.0.lock() else {
        return;
    };
    g.session = Some(OverlayStepSession {
        meta: meta.clone(),
        steps,
        current: 0,
    });
}

/// Global **Shift+Enter**: next overlay step, or dismiss if there is none / past the last step.
fn overlay_shift_enter(app: &AppHandle) {
    let next_boxes: Option<(CaptureMeta, Vec<ModelBox>)> = {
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
        sess.current += 1;
        if sess.current >= sess.steps.len() {
            g.session = None;
            None
        } else {
            let meta = sess.meta.clone();
            let boxes = sess.steps[sess.current].clone();
            Some((meta, boxes))
        }
    };

    match next_boxes {
        None => overlay_dismiss_impl(app),
        Some((meta, boxes)) => {
            if let Err(e) = show_overlay_window(app, &meta) {
                eprintln!("scope: overlay step window: {e}");
            }
            if let Err(e) = emit_overlay_boxes(app, &meta, &boxes) {
                eprintln!("scope: overlay step emit: {e}");
            }
            std::thread::sleep(Duration::from_millis(80));
            let _ = emit_overlay_boxes(app, &meta, &boxes);
            // Hook: foreground scroll / capture refresh for subsequent steps goes here.
        }
    }
}

fn run_macro_hotkey_flow(app: &AppHandle, macro_id: String) {
    let app = app.clone();
    std::thread::spawn(move || {
        let Some(m) = macro_by_id(&app, &macro_id) else {
            let payload = MacroFlowResult {
                macro_name: "(error)".into(),
                prompt_sent: String::new(),
                reply: format!("Macro `{macro_id}` was not found. Save macros again from the menu."),
                capture_ok: false,
                capture_error: None,
            };
            let _ = show_macro_result_window(&app, payload);
            return;
        };

        // v1: active-window capture + overlay alignment.
        let (capture, capture_error) = match capture_active_window_impl(&app) {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };

        let capture_ok = capture.is_some();

        let (prompt_sent, reply, boxes_opt, meta_opt) = if let Some((path, meta)) = capture {
            let image_path = Some(path.to_string_lossy().into_owned());
            let prompt_sent = macro_prompt::full_prompt_for_log(
                &m,
                Some((meta.image_width, meta.image_height)),
            );
            let use_mock_boxes = std::env::var("SCOPE_MOCK_BOXES")
                .map(|v| {
                    let v = v.to_ascii_lowercase();
                    v == "1" || v == "true" || v == "yes"
                })
                .unwrap_or(false);

            let raw = if use_mock_boxes {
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
                        },
                        ModelBox {
                            label: "Bottom".into(),
                            x: 24,
                            y: meta.image_height.saturating_sub(meta.image_height / 4).max(0),
                            w: meta.image_width.saturating_sub(48).max(120),
                            h: (meta.image_height / 5).max(40),
                        },
                    ],
                })
                .unwrap_or_else(|_| "{\"summary\":\"Mock highlights\",\"anchors\":[],\"boxes\":[]}".into())
            } else {
                let params = AiChatParams {
                    provider: Some("gemini".into()),
                    messages: macro_prompt::build_macro_flow_messages(
                        &m,
                        Some((meta.image_width, meta.image_height)),
                    ),
                    image_path,
                };
                match ai::chat(params) {
                    Ok(text) => text,
                    Err(e) => format!("Error: {e}"),
                }
            };

            // Parse JSON: text anchors (→ OCR boxes) and/or legacy pixel boxes.
            match serde_json::from_str::<ModelVisionResponse>(&raw) {
                Ok(parsed) => {
                    let boxes = resolve_highlight_boxes(&path, &meta, &parsed);
                    let reply = if parsed.summary.trim().is_empty() {
                        format!("{} highlight(s).", boxes.len())
                    } else {
                        parsed.summary
                    };
                    (prompt_sent, reply, Some(boxes), Some(meta))
                }
                Err(_) => (prompt_sent, raw, None, Some(meta)),
            }
        } else {
            let err = capture_error.clone().unwrap_or_else(|| "capture failed".to_string());
            (format!("(AI not called — no PNG.) {err}"), format!("Capture failed: {err}"), None, None)
        };

        let payload = MacroFlowResult {
            macro_name: m.name.clone(),
            prompt_sent,
            reply,
            capture_ok,
            capture_error,
        };

        // Overlay: dismiss leftover runs unless we drew new highlights this run.
        if let (Some(meta), Some(boxes)) = (meta_opt.as_ref(), boxes_opt.as_ref()) {
            if boxes.is_empty() {
                overlay_dismiss_impl(&app);
            } else {
                overlay_begin_session(&app, meta, vec![boxes.clone()]);
                match show_overlay_window(&app, meta) {
                    Ok((_, just_created)) => {
                        if let Err(e) = emit_overlay_boxes(&app, meta, boxes) {
                            eprintln!("scope: overlay emit: {e}");
                        }
                        if just_created {
                            std::thread::sleep(Duration::from_millis(350));
                            if let Err(e) = emit_overlay_boxes(&app, meta, boxes) {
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

        if let Err(e) = show_macro_result_window(&app, payload) {
            eprintln!("scope: macro result window: {e}");
            let _ = app.emit_to(
                "main",
                "scope:macro-flow-window-error",
                format!("Could not open result window: {e}"),
            );
        }
    });
}

/// Capture folder path for Help (generic notation: `%LOCALAPPDATA%\…` on Windows, `~/…` on Unix).
#[tauri::command]
fn get_captures_dir(app: tauri::AppHandle) -> Result<String, String> {
    let path = captures_dir(&app)?;
    path
        .to_str()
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

/// One-shot chat completion (non-streaming). Keys and default provider come from `src-tauri/.env`.
#[tauri::command]
fn ai_chat(params: AiChatParams) -> Result<String, String> {
    ai::chat(params)
}

#[tauri::command]
fn save_macros(app: tauri::AppHandle, macros: Vec<MacroDef>) -> Result<(), String> {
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    load_dotenv();

    tauri::Builder::default()
        .manage(OverlayNavigator::default())
        .setup(|app| {
            prune_captures_older_than_week(app.handle());
            let window = app
                .get_webview_window("main")
                .expect("main window must exist");
            let _ = window.set_size(PhysicalSize::new(OVERLAY_WIDTH, OVERLAY_HEIGHT));
            let _ = place_bottom_right(&window, OVERLAY_WIDTH, OVERLAY_HEIGHT);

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
            get_captures_dir,
            hide_macro_result_window,
            load_macros,
            save_macros,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
