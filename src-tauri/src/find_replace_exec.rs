//! Windows-only: **overlay suggestion execute** — uses the cached capture anchor (click), selects the
//! original span (`find` length via Shift+→), **deletes** it, then **inserts** the suggestion (`replace`)
//! from the clipboard. No in-app Find/Replace dialog.
//!
//! Flow: `SetForegroundWindow` → click cached screen point → optional **←** (`SCOPE_EDIT_PRE_SELECT_LEFT`,
//! default **1**) so the caret matches the start of `find` after Chrome snaps one unit in → extend
//! selection → **Backspace** (remove) →
//! optional **Ctrl+V** (insert). Chunked Shift+arrow pacing keeps Chrome/Docs responsive.
//!
//! **Debug:** set env `SCOPE_EDIT_DEBUG=1` (or `true`) and watch **stderr** where the app was started
//! (`cargo tauri dev`, or a console attached to the built `.exe`) for per-step timings.

use std::thread;
use std::time::Duration;

#[cfg(windows)]
use std::sync::OnceLock;
#[cfg(windows)]
use std::time::Instant;

/// `SCOPE_EDIT_DEBUG=1` / `true` / `yes` — logs to **stderr** from the edit automation path.
#[cfg(windows)]
pub fn edit_debug_enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| {
        std::env::var("SCOPE_EDIT_DEBUG")
            .ok()
            .map(|v| {
                let v = v.trim().to_ascii_lowercase();
                v == "1" || v == "true" || v == "yes"
            })
            .unwrap_or(false)
    })
}

#[cfg(windows)]
pub fn edit_debug_line(msg: impl std::fmt::Display) {
    if edit_debug_enabled() {
        eprintln!("[scope:edit] {msg}");
    }
}

#[cfg(windows)]
struct EditStopwatch {
    start: Instant,
    last: Instant,
}

#[cfg(windows)]
impl EditStopwatch {
    fn new() -> Self {
        let t = Instant::now();
        Self { start: t, last: t }
    }

    fn step(&mut self, label: &str) {
        if !edit_debug_enabled() {
            return;
        }
        let now = Instant::now();
        let delta = now.duration_since(self.last).as_millis();
        let total = now.duration_since(self.start).as_millis();
        eprintln!(
            "[scope:edit] {:<44} +{:>5}ms   total {:>6}ms",
            label, delta, total
        );
        self.last = now;
    }
}

#[cfg(windows)]
use windows::Win32::Foundation::{HWND, POINT};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, VIRTUAL_KEY,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos, SetForegroundWindow};

#[cfg(windows)]
const VK_CONTROL: VIRTUAL_KEY = VIRTUAL_KEY(0x11);
#[cfg(windows)]
const VK_V: VIRTUAL_KEY = VIRTUAL_KEY(0x56);
#[cfg(windows)]
const VK_SHIFT: VIRTUAL_KEY = VIRTUAL_KEY(0x10);
#[cfg(windows)]
const VK_RIGHT: VIRTUAL_KEY = VIRTUAL_KEY(0x27);
#[cfg(windows)]
const VK_LEFT: VIRTUAL_KEY = VIRTUAL_KEY(0x25);
#[cfg(windows)]
const VK_BACK: VIRTUAL_KEY = VIRTUAL_KEY(0x08);

#[cfg(windows)]
fn key_in(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let mut flags = windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(0);
    if key_up {
        flags = KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0usize,
            },
        },
    }
}

/// Best-effort release of modifier keys after long `Shift+→` / `Ctrl+V` sequences. If the OS or
/// Chrome still thinks Shift/Ctrl is held, the caret and typing stay wrong until the next key.
#[cfg(windows)]
fn release_sticky_modifiers() -> Result<(), String> {
    let vks = [
        VIRTUAL_KEY(0xA0), // VK_LSHIFT
        VIRTUAL_KEY(0xA1), // VK_RSHIFT
        VIRTUAL_KEY(0xA2), // VK_LCONTROL
        VIRTUAL_KEY(0xA3), // VK_RCONTROL
        VIRTUAL_KEY(0xA4), // VK_LMENU
        VIRTUAL_KEY(0xA5), // VK_RMENU
        VK_SHIFT,
        VK_CONTROL,
        VIRTUAL_KEY(0x12), // VK_MENU (Alt)
    ];
    let mut inputs: Vec<INPUT> = Vec::with_capacity(vks.len());
    for vk in vks {
        inputs.push(key_in(vk, true));
    }
    let n = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if n as usize != inputs.len() {
        return Err(format!(
            "modifier release SendInput sent {n} of {}",
            inputs.len()
        ));
    }
    Ok(())
}

#[cfg(windows)]
struct ModifierReleaseGuard;

#[cfg(windows)]
impl Drop for ModifierReleaseGuard {
    fn drop(&mut self) {
        if let Err(e) = release_sticky_modifiers() {
            edit_debug_line(format!("modifier release (non-fatal): {e}"));
        } else {
            edit_debug_line("modifier release (Shift/Ctrl/Alt keyup burst) ok");
        }
    }
}

#[cfg(windows)]
fn send_inputs(inputs: &[INPUT]) -> Result<(), String> {
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if n as usize != inputs.len() {
        return Err(format!("SendInput sent {n} of {} key events", inputs.len()));
    }
    Ok(())
}

/// Ctrl+<vk> (press together).
#[cfg(windows)]
fn chord_ctrl(vk: VIRTUAL_KEY) -> Result<(), String> {
    send_inputs(&[
        key_in(VK_CONTROL, false),
        key_in(vk, false),
        key_in(vk, true),
        key_in(VK_CONTROL, true),
    ])
}

#[cfg(windows)]
fn tap_key(vk: VIRTUAL_KEY) -> Result<(), String> {
    send_inputs(&[key_in(vk, false), key_in(vk, true)])
}

/// Pasted replacement must end with whitespace for Docs; append one space only if missing.
#[cfg(windows)]
fn replace_for_clipboard(replace: &str) -> String {
    if replace.is_empty() {
        return String::new();
    }
    if replace
        .chars()
        .next_back()
        .is_some_and(|c| c.is_whitespace())
    {
        replace.to_string()
    } else {
        format!("{replace} ")
    }
}

#[cfg(windows)]
fn clipboard_set(text: &str) -> Result<(), String> {
    use arboard::Clipboard;
    Clipboard::new()
        .map_err(|e| format!("clipboard: {e}"))?
        .set_text(text)
        .map_err(|e| format!("clipboard set: {e}"))
}

#[cfg(windows)]
fn mouse_click_left(screen_x: i32, screen_y: i32) -> Result<(), String> {
    unsafe {
        let mut prev = POINT::default();
        let _ = GetCursorPos(&mut prev);
        SetCursorPos(screen_x, screen_y)
            .map_err(|e| format!("SetCursorPos({screen_x},{screen_y}): {e} — click failed"))?;
        let down = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_LEFTDOWN,
                    time: 0,
                    dwExtraInfo: 0usize,
                },
            },
        };
        let up = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_LEFTUP,
                    time: 0,
                    dwExtraInfo: 0usize,
                },
            },
        };
        let n = SendInput(&[down, up], std::mem::size_of::<INPUT>() as i32);
        if n != 2 {
            let _ = SetCursorPos(prev.x, prev.y);
            return Err(format!("mouse click SendInput failed (sent {n})"));
        }
        let _ = SetCursorPos(prev.x, prev.y);
        Ok(())
    }
}

#[cfg(windows)]
fn shift_select_right_n_fast(n: usize) -> Result<(), String> {
    if n == 0 {
        return Ok(());
    }
    let mut inputs: Vec<INPUT> = Vec::with_capacity(2 + n * 2 + 2);
    inputs.push(key_in(VK_SHIFT, false));
    for _ in 0..n {
        inputs.push(key_in(VK_RIGHT, false));
        inputs.push(key_in(VK_RIGHT, true));
    }
    inputs.push(key_in(VK_SHIFT, true));
    send_inputs(&inputs)
}

#[cfg(windows)]
fn shift_select_right_n_chunked(
    n: usize,
    chunk: usize,
    between_chunks_ms: u64,
) -> Result<(), String> {
    if n == 0 {
        return Ok(());
    }
    let chunk = chunk.max(8);
    send_inputs(&[key_in(VK_SHIFT, false)])?;
    let mut sent = 0usize;
    while sent < n {
        let take = (n - sent).min(chunk);
        let mut inputs: Vec<INPUT> = Vec::with_capacity(take * 2);
        for _ in 0..take {
            inputs.push(key_in(VK_RIGHT, false));
            inputs.push(key_in(VK_RIGHT, true));
        }
        send_inputs(&inputs)?;
        sent += take;
        if sent < n && between_chunks_ms > 0 {
            thread::sleep(Duration::from_millis(between_chunks_ms));
        }
    }
    send_inputs(&[key_in(VK_SHIFT, true)])
}

#[cfg(windows)]
fn shift_select_right_n_throttled(n: usize, between_ms: u64) -> Result<(), String> {
    if n == 0 {
        return Ok(());
    }
    send_inputs(&[key_in(VK_SHIFT, false)])?;
    for i in 0..n {
        if i > 0 && between_ms > 0 {
            thread::sleep(Duration::from_millis(between_ms));
        }
        send_inputs(&[key_in(VK_RIGHT, false), key_in(VK_RIGHT, true)])?;
    }
    send_inputs(&[key_in(VK_SHIFT, true)])?;
    Ok(())
}

/// Click cached anchor → `Shift+→` ×N → **delete** → optional **insert**.
/// N defaults to **UTF-16 code unit count** (`SCOPE_EDIT_ARROW_UNITS=utf16`) to match Chrome / Google Docs;
/// use `SCOPE_EDIT_ARROW_UNITS=chars` for Rust Unicode scalar count.
#[cfg(windows)]
pub fn execute_overlay_suggestion(
    hwnd: HWND,
    screen_x: i32,
    screen_y: i32,
    find: &str,
    replace: &str,
) -> Result<(), String> {
    let mut sw = EditStopwatch::new();
    sw.step("worker thread entered");

    if find.is_empty() {
        edit_debug_line("error: find text is empty");
        return Err("find text is empty".into());
    }

    let focus_ms: u64 = std::env::var("SCOPE_DIRECT_FOCUS_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(35);
    let after_click_ms: u64 = std::env::var("SCOPE_DIRECT_AFTER_CLICK_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(28);
    let between_key_ms: u64 = std::env::var("SCOPE_DIRECT_BETWEEN_KEY_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let shift_chunk: usize = std::env::var("SCOPE_DIRECT_SHIFT_CHUNK")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(56);
    let between_chunk_ms: u64 = std::env::var("SCOPE_DIRECT_BETWEEN_CHUNK_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(6);

    let arrow_units = std::env::var("SCOPE_EDIT_ARROW_UNITS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "utf16".to_string());

    let n_select = if matches!(
        arrow_units.as_str(),
        "char" | "chars" | "scalar" | "unicode"
    ) {
        find.chars().count()
    } else {
        find.encode_utf16().count()
    };

    if n_select == 0 {
        edit_debug_line("error: find has no characters / zero arrow steps");
        return Err("find text has no characters".into());
    }

    let _mod_release = ModifierReleaseGuard;

    if edit_debug_enabled() {
        eprintln!(
            "[scope:edit] params: hwnd={:p} click=({},{}) arrow_steps={} (units={}) find_chars={} find_utf16={} replace_utf16={} focus_ms={} after_click_ms={} between_key_ms={} chunk={} between_chunk_ms={}",
            hwnd.0,
            screen_x,
            screen_y,
            n_select,
            arrow_units,
            find.chars().count(),
            find.encode_utf16().count(),
            replace.encode_utf16().count(),
            focus_ms,
            after_click_ms,
            between_key_ms,
            shift_chunk,
            between_chunk_ms,
        );
    }

    unsafe {
        if hwnd.0.is_null() {
            edit_debug_line("error: HWND null");
            return Err("Invalid target window handle.".into());
        }
        let fg = SetForegroundWindow(hwnd);
        if edit_debug_enabled() && !fg.as_bool() {
            edit_debug_line(
                "warning: SetForegroundWindow returned false (focus may not have changed)",
            );
        }
    }
    sw.step("SetForegroundWindow");
    thread::sleep(Duration::from_millis(focus_ms));
    sw.step(&format!("sleep focus_ms={focus_ms}"));

    mouse_click_left(screen_x, screen_y).map_err(|e| {
        edit_debug_line(format!("error at mouse_click_left: {e}"));
        e
    })?;
    sw.step("mouse_click_left ok");
    thread::sleep(Duration::from_millis(after_click_ms));
    sw.step(&format!("sleep after_click_ms={after_click_ms}"));

    // After click, Chrome/Docs often leave the caret **one code unit** to the right of the ideal
    // start, so Shift+→×N deletes from the wrong origin (e.g. leaves `[`, eats the space after `]`).
    // Default **1× Left** realigns; set `SCOPE_EDIT_PRE_SELECT_LEFT=0` if your anchor is already exact.
    let pre_left: usize = std::env::var("SCOPE_EDIT_PRE_SELECT_LEFT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    if pre_left > 0 {
        edit_debug_line(format!(
            "LEFT tap x{pre_left} (before Shift+Right — aligns caret to start of find)"
        ));
        for _ in 0..pre_left {
            tap_key(VK_LEFT).map_err(|e| {
                edit_debug_line(format!("error at pre Left tap: {e}"));
                e
            })?;
        }
        let after_pre_left = std::env::var("SCOPE_EDIT_AFTER_PRE_LEFT_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(12u64);
        thread::sleep(Duration::from_millis(after_pre_left));
        sw.step(&format!(
            "pre_select Left x{pre_left} + sleep {after_pre_left}ms"
        ));
    }

    if between_key_ms > 0 {
        edit_debug_line(format!(
            "shift_select THROTTLED n={n_select} ms={between_key_ms}"
        ));
        shift_select_right_n_throttled(n_select, between_key_ms).map_err(|e| {
            edit_debug_line(format!("error at shift_select throttled: {e}"));
            e
        })?;
    } else if n_select <= shift_chunk {
        edit_debug_line(format!("shift_select FAST n={n_select}"));
        shift_select_right_n_fast(n_select).map_err(|e| {
            edit_debug_line(format!("error at shift_select fast: {e}"));
            e
        })?;
    } else {
        edit_debug_line(format!(
            "shift_select CHUNKED n={n_select} chunk={shift_chunk} gap_ms={between_chunk_ms}"
        ));
        shift_select_right_n_chunked(n_select, shift_chunk, between_chunk_ms).map_err(|e| {
            edit_debug_line(format!("error at shift_select chunked: {e}"));
            e
        })?;
    }
    sw.step("shift+Right selection complete");

    let after_sel = std::env::var("SCOPE_DIRECT_AFTER_SELECT_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(15);
    thread::sleep(Duration::from_millis(after_sel));
    sw.step(&format!("sleep after_select_ms={after_sel}"));

    tap_key(VK_BACK).map_err(|e| {
        edit_debug_line(format!("error at Backspace (delete selection): {e}"));
        e
    })?;
    sw.step("Backspace (delete selected find text)");

    let after_del = std::env::var("SCOPE_DIRECT_AFTER_DELETE_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(18);
    thread::sleep(Duration::from_millis(after_del));
    sw.step(&format!("sleep after_delete_ms={after_del}"));

    let paste_text = replace_for_clipboard(replace);
    if !paste_text.is_empty() {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
        let refocus_ms: u64 = std::env::var("SCOPE_EDIT_REFORCUS_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(45);
        thread::sleep(Duration::from_millis(refocus_ms));
        sw.step(&format!(
            "SetForegroundWindow before paste + sleep reforcus_ms={refocus_ms}"
        ));

        clipboard_set(&paste_text).map_err(|e| {
            edit_debug_line(format!("error at clipboard_set: {e}"));
            e
        })?;
        sw.step("clipboard_set(paste with trailing space)");
        let before_ins = std::env::var("SCOPE_DIRECT_BEFORE_INSERT_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(28);
        thread::sleep(Duration::from_millis(before_ins));
        sw.step(&format!("sleep before_insert_ms={before_ins}"));

        chord_ctrl(VK_V).map_err(|e| {
            edit_debug_line(format!("error at Ctrl+V paste: {e}"));
            e
        })?;
        sw.step("Ctrl+V paste");

        let after_ins = std::env::var("SCOPE_DIRECT_AFTER_INSERT_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(75);
        thread::sleep(Duration::from_millis(after_ins));
        sw.step(&format!("sleep after_insert_ms={after_ins}"));
    } else {
        edit_debug_line("(replace empty — skip insert)");
        sw.step("done (delete only)");
    }

    sw.step("execute_overlay_suggestion OK");
    Ok(())
}
