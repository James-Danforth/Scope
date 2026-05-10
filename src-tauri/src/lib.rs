mod ai;
mod macro_prompt;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use screenshots::Screen;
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
        if let Err(e) = s.parse::<tauri_plugin_global_shortcut::Shortcut>() {
            return Err(format!("Invalid hotkey `{s}`: {e}"));
        }
    }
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

        let (capture_path, capture_error) = match capture_primary_display_impl(&app) {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        let capture_ok = capture_path.is_some();

        let (prompt_sent, reply) = if let Some(path) = capture_path {
            let image_path = Some(path.to_string_lossy().into_owned());
            let prompt_sent = macro_prompt::full_prompt_for_log(&m);
            let params = AiChatParams {
                provider: Some("gemini".into()),
                messages: macro_prompt::build_macro_flow_messages(&m),
                image_path,
            };
            let reply = match ai::chat(params) {
                Ok(text) => text,
                Err(e) => format!("Error: {e}"),
            };
            (prompt_sent, reply)
        } else {
            let err = capture_error
                .clone()
                .unwrap_or_else(|| "capture failed".to_string());
            (
                format!("(AI not called — no PNG.) {err}"),
                format!("Capture failed: {err}"),
            )
        };

        let payload = MacroFlowResult {
            macro_name: m.name.clone(),
            prompt_sent,
            reply,
            capture_ok,
            capture_error,
        };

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
