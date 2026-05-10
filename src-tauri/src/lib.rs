use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use screenshots::Screen;
use tauri::{Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

/// Fixed width: room for side sheet + orb column without resizing (avoids WebView2 flash / re-anchor).
const OVERLAY_WIDTH: u32 = 340;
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
    /// Human-readable chord, e.g. "Fn + S + email"
    pub trigger: String,
    /// Shown in the menu; later wired to AI intent / prompt template
    pub description: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct MacrosFile {
    macros: Vec<MacroDef>,
}

fn default_macros() -> Vec<MacroDef> {
    vec![MacroDef {
        id: "example-email".into(),
        name: "Polish email".into(),
        trigger: "Fn + S + email".into(),
        description: "Capture the screen and ask the model to improve tone and clarity.".into(),
    }]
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

/// Saves a PNG of the **primary** display under app local data (`captures/`).
#[tauri::command]
fn capture_primary_display(app: tauri::AppHandle) -> Result<(), String> {
    let screens = Screen::all().map_err(|e| e.to_string())?;
    let screen = screens
        .iter()
        .find(|s| s.display_info.is_primary)
        .or_else(|| screens.first())
        .ok_or_else(|| "no displays found".to_string())?;

    let image = screen.capture().map_err(|e| e.to_string())?;

    let dir = captures_dir(&app)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let path = dir.join(format!("capture-{ms}.png"));
    image.save(&path).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn load_macros(app: tauri::AppHandle) -> Result<Vec<MacroDef>, String> {
    let path = macros_path(&app)?;
    if !path.exists() {
        return Ok(default_macros());
    }
    let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let parsed: MacrosFile = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(parsed.macros)
}

#[tauri::command]
fn save_macros(app: tauri::AppHandle, macros: Vec<MacroDef>) -> Result<(), String> {
    let dir = scope_dir(&app)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = macros_path(&app)?;
    let body = MacrosFile { macros };
    let json = serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            prune_captures_older_than_week(app.handle());
            let window = app
                .get_webview_window("main")
                .expect("main window must exist");
            let _ = window.set_size(PhysicalSize::new(OVERLAY_WIDTH, OVERLAY_HEIGHT));
            let _ = place_bottom_right(&window, OVERLAY_WIDTH, OVERLAY_HEIGHT);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            capture_primary_display,
            get_captures_dir,
            load_macros,
            save_macros,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
