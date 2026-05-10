mod ai;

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

/// Default global shortcut: **Ctrl+Alt+Shift+C** → capture primary display (same as toolbar).
/// Refactor later when macros / user settings own shortcuts.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const CAPTURE_HOTKEY: &str = "ctrl+alt+shift+c";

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

fn load_macros_impl(app: &AppHandle) -> Result<Vec<MacroDef>, String> {
    let path = macros_path(app)?;
    if !path.exists() {
        return Ok(default_macros());
    }
    let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let parsed: MacrosFile = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(parsed.macros)
}

fn first_macro(app: &AppHandle) -> MacroDef {
    load_macros_impl(app)
        .ok()
        .and_then(|v| v.into_iter().next())
        .unwrap_or_else(|| default_macros().into_iter().next().expect("default has one macro"))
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
    /// When true, `reply` is canned (no provider API call). Set `SCOPE_REAL_AI_ON_HOTKEY=1` to call the real backend later.
    pub mock: bool,
}

fn build_mock_macro_reply(m: &MacroDef, capture_ok: bool) -> String {
    let cap = if capture_ok {
        "Capture: OK — PNG saved under your Scope captures folder."
    } else {
        "Capture: failed — see capture error in this panel. (Mock reply still shown for UI.)"
    };
    format!(
        "── Mock AI response (no API call) ──\n\n\
{cap}\n\n\
**Macro:** {}\n**Trigger (label):** {}\n\n\
**Pretend model output:**\n\
Based on the latest screenshot and your intent (“{}…”), \
here is a concise fake summary: the UI is readable and the workflow is testable. \
When Gemini/OpenAI/etc. is wired to this path, this block will show the real model text.\n\n\
*(End of mock.)*",
        m.name,
        m.trigger,
        m.description.chars().take(120).collect::<String>()
    )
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

fn schedule_macro_result_window(app: AppHandle, payload: MacroFlowResult) {
    std::thread::spawn(move || {
        if let Err(e) = show_macro_result_window(&app, payload) {
            eprintln!("scope: macro result window: {e}");
        }
    });
}

fn run_macro_hotkey_flow(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let m = first_macro(&app);
        let prompt_sent = format!(
            "You are Scope’s desktop assistant. Follow this macro.\n\n\
Macro name: {}\n\
Trigger (label): {}\n\n\
User intent / instructions:\n{}",
            m.name, m.trigger, m.description
        );

        let capture_result = capture_primary_display_impl(&app);
        let capture_ok = capture_result.is_ok();
        let capture_error = capture_result.err();

        let use_real_ai = std::env::var("SCOPE_REAL_AI_ON_HOTKEY")
            .map(|v| {
                let v = v.to_ascii_lowercase();
                v == "1" || v == "true" || v == "yes"
            })
            .unwrap_or(false);

        let (reply, mock) = if use_real_ai {
            let params = AiChatParams {
                provider: None,
                messages: vec![
                    ai::types::AiMessage {
                        role: "user".into(),
                        content: format!("{prompt_sent}\n\n(Image: latest capture was saved to disk; vision not wired yet — describe what you would do once image input exists.)"),
                    },
                ],
            };
            match ai::chat(params) {
                Ok(text) => (text, false),
                Err(e) => (
                    format!("AI error (real call): {e}\n\n{}", build_mock_macro_reply(&m, capture_ok)),
                    true,
                ),
            }
        } else {
            (build_mock_macro_reply(&m, capture_ok), true)
        };

        let payload = MacroFlowResult {
            macro_name: m.name.clone(),
            prompt_sent,
            reply,
            capture_ok,
            capture_error,
            mock,
        };

        if let Err(e) = show_macro_result_window(&app, payload) {
            eprintln!("scope: macro result window: {e}");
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

fn capture_primary_display_impl(app: &AppHandle) -> Result<(), String> {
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
    Ok(())
}

/// Saves a PNG of the **primary** display under app local data (`captures/`).
#[tauri::command]
fn capture_primary_display(app: tauri::AppHandle) -> Result<(), String> {
    capture_primary_display_impl(&app)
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

/// Dev helper: same UI payload as the hotkey, **without** capture and **always** mock — for layout testing from Help.
#[tauri::command]
fn simulate_macro_flow_ui(app: tauri::AppHandle) -> Result<(), String> {
    let m = first_macro(&app);
    let prompt_sent = format!(
        "You are Scope’s desktop assistant. Follow this macro.\n\n\
Macro name: {}\n\
Trigger (label): {}\n\n\
User intent / instructions:\n{}",
        m.name, m.trigger, m.description
    );
    let reply = build_mock_macro_reply(&m, true);
    let payload = MacroFlowResult {
        macro_name: m.name.clone(),
        prompt_sent,
        reply,
        capture_ok: true,
        capture_error: None,
        mock: true,
    };
    schedule_macro_result_window(app, payload);
    Ok(())
}

/// One-shot chat completion (non-streaming). Keys and default provider come from `src-tauri/.env`.
#[tauri::command]
fn ai_chat(params: AiChatParams) -> Result<String, String> {
    ai::chat(params)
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
                use tauri_plugin_global_shortcut::{Builder, ShortcutState};
                match Builder::new().with_shortcuts([CAPTURE_HOTKEY]) {
                    Ok(builder) => {
                        let plugin = builder
                            .with_handler(|app, _shortcut, event| {
                                if event.state == ShortcutState::Pressed {
                                    run_macro_hotkey_flow(app);
                                }
                            })
                            .build();
                        if let Err(e) = app.handle().plugin(plugin) {
                            eprintln!("scope: global shortcut plugin failed: {e}");
                        }
                    }
                    Err(e) => eprintln!("scope: could not register {CAPTURE_HOTKEY}: {e}"),
                }
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ai_chat,
            capture_primary_display,
            get_captures_dir,
            hide_macro_result_window,
            load_macros,
            save_macros,
            simulate_macro_flow_ui,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
