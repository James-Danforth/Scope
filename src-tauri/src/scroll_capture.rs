//! Autoscroll the foreground window with `SendInput` (wheel) and capture vertical slices as PNGs.

#[cfg(windows)]
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::time::Duration;

use tauri::AppHandle;

use crate::CaptureMeta;
#[cfg(windows)]
use crate::{capture_rect_to_rgba, hwnd_client_rect_on_screen, next_capture_png_path};

#[cfg(windows)]
use windows::Win32::Foundation::{HWND, POINT};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_KEYUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_MENU, VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT, VK_SHIFT,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, SetCursorPos, SetForegroundWindow,
};

static SCROLL_CAPTURE_CANCELLED: AtomicBool = AtomicBool::new(false);

fn request_scroll_capture_cancel() {
    SCROLL_CAPTURE_CANCELLED.store(true, Ordering::SeqCst);
}

fn reset_scroll_capture_cancel() {
    SCROLL_CAPTURE_CANCELLED.store(false, Ordering::SeqCst);
}

fn scroll_capture_cancel_requested() -> bool {
    SCROLL_CAPTURE_CANCELLED.load(Ordering::SeqCst)
}

#[cfg(windows)]
fn shift_enter_pressed() -> bool {
    unsafe {
        (GetAsyncKeyState(VK_RETURN.0 as i32) as u16 & 0x8000) != 0
            && (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0
    }
}

#[cfg(windows)]
fn scroll_capture_should_stop() -> bool {
    if shift_enter_pressed() {
        request_scroll_capture_cancel();
    }
    scroll_capture_cancel_requested()
}

#[cfg(windows)]
fn sleep_settle_while_watching_stop(total_ms: u64) {
    let mut remaining = total_ms;
    while remaining > 0 {
        let step = remaining.min(25);
        std::thread::sleep(Duration::from_millis(step));
        remaining -= step;
        if shift_enter_pressed() {
            request_scroll_capture_cancel();
        }
    }
}

/// Returns `true` if any wheel-modifying key (Ctrl/Shift/Alt) is currently held by the OS, either
/// physically or via a prior synthetic key event.
///
/// Why this matters: `SendInput` wheel events carry **no** modifier state — they're interpreted
/// against the OS's current keyboard state. Global hotkeys (e.g. `Ctrl+Shift+1`) commonly leave
/// the user still holding those modifiers when the macro fires. If Ctrl is held when the wheel
/// event reaches a browser or IDE, the app treats it as **zoom**, not scroll. Shift+wheel becomes
/// horizontal scroll in many apps, which also breaks slice navigation.
#[cfg(windows)]
fn any_chrome_modifier_pressed() -> bool {
    unsafe {
        const MODS: [u16; 3] = [VK_CONTROL.0, VK_SHIFT.0, VK_MENU.0];
        MODS.iter()
            .any(|vk| (GetAsyncKeyState(*vk as i32) as u16 & 0x8000) != 0)
    }
}

/// Synthesize key-up events for every Ctrl/Shift/Alt variant currently reported as held.
///
/// Used as a fallback when the user has been holding a modifier longer than our wait budget (stuck
/// key, sticky-keys, accessibility software, etc.). Sending an extra KEYUP is harmless even if the
/// key isn't physically down — the OS just records "not pressed" and moves on.
#[cfg(windows)]
fn force_release_chrome_modifiers() {
    let vks: [VIRTUAL_KEY; 9] = [
        VK_LCONTROL,
        VK_RCONTROL,
        VK_CONTROL,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_SHIFT,
        VK_LMENU,
        VK_RMENU,
        VK_MENU,
    ];
    let mut inputs: Vec<INPUT> = Vec::with_capacity(vks.len());
    unsafe {
        for vk in vks {
            if (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 {
                let ki = KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0usize,
                };
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 { ki },
                });
            }
        }
        if !inputs.is_empty() {
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

/// Block until the user has released every wheel-modifying key, then return. If they're still held
/// after `timeout_ms`, synthesize the KEYUPs ourselves so we don't strand the macro. Polls cheaply
/// every 8ms, which is well under typical human release latency (~50-150ms after a hotkey press).
///
/// This is the linchpin fix for the "macro zoomed the page instead of scrolling" symptom.
#[cfg(windows)]
fn wait_for_modifier_release(timeout_ms: u64) {
    let start = std::time::Instant::now();
    while any_chrome_modifier_pressed() {
        if start.elapsed() >= Duration::from_millis(timeout_ms) {
            force_release_chrome_modifiers();
            return;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn visual_thumb_similar(a: &[u8], b: &[u8], max_mean_abs_diff: f32) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let sum: u64 = a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| x.abs_diff(*y) as u64)
        .sum();
    let mean = sum as f32 / a.len() as f32;
    mean <= max_mean_abs_diff
}

#[cfg(windows)]
const THUMB_W: u32 = 72;
#[cfg(windows)]
const THUMB_H: u32 = 72;

/// 72×72 grayscale "did the view change?" thumbnail computed directly from the in-memory RGBA
/// buffer. Nearest-neighbor sampling is good enough for stuck-detection and avoids a PNG decode +
/// `image::imageops::resize` round-trip (~50-100ms per slice on typical client areas).
#[cfg(windows)]
fn rgba_thumb_y_fingerprint(buf: &[u8], w: u32, h: u32) -> Vec<u8> {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || buf.len() < expected {
        return vec![0u8; (THUMB_W * THUMB_H) as usize];
    }
    let mut out = Vec::with_capacity((THUMB_W * THUMB_H) as usize);
    for ty in 0..THUMB_H {
        let sy = ((ty as u64) * (h as u64) / (THUMB_H as u64)) as u32;
        for tx in 0..THUMB_W {
            let sx = ((tx as u64) * (w as u64) / (THUMB_W as u64)) as u32;
            let i = ((sy * w + sx) * 4) as usize;
            let r = buf[i] as u32;
            let g = buf[i + 1] as u32;
            let b = buf[i + 2] as u32;
            let y = ((r * 299 + g * 587 + b * 114) / 1000) as u8;
            out.push(y);
        }
    }
    out
}

/// One slice in flight: raw RGBA already captured (so the EOF compare can run synchronously) plus
/// a background thread that's encoding + writing the PNG concurrently with the next scroll.
#[cfg(windows)]
struct PendingSlice {
    path: std::path::PathBuf,
    meta: CaptureMeta,
    thumb: Vec<u8>,
    save: std::thread::JoinHandle<Result<(), String>>,
}

#[cfg(windows)]
fn capture_slice_async(
    app: &AppHandle,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
) -> Result<PendingSlice, String> {
    let buf = capture_rect_to_rgba(left, top, width, height)?;
    let thumb = rgba_thumb_y_fingerprint(&buf, width, height);
    let path = next_capture_png_path(app)?;
    let meta = CaptureMeta {
        left,
        top,
        width,
        height,
        image_width: width,
        image_height: height,
    };
    let save_path = path.clone();
    let save = std::thread::spawn(move || -> Result<(), String> {
        let img = image::RgbaImage::from_raw(width, height, buf)
            .ok_or_else(|| "failed to build RGBA image".to_string())?;
        img.save(&save_path).map_err(|e| e.to_string())?;
        Ok(())
    });
    Ok(PendingSlice {
        path,
        meta,
        thumb,
        save,
    })
}

/// Windows `WHEEL_DELTA` unit (one “notch”). Negative → rotate toward user → content scrolls down.
#[cfg(windows)]
const WHEEL_NOTCH: i32 = 120;

/// `SendInput` wheel events are delivered to the window **under the mouse cursor**, not the focused
/// window. Snap the cursor once, fire `count` wheel ticks (`delta_per` each, normally −120), then
/// restore the previous cursor.
#[cfg(windows)]
fn send_wheel_notches_at_screen_point(
    screen_x: i32,
    screen_y: i32,
    delta_per: i32,
    count: usize,
    inter_notch_ms: u64,
) -> Result<(), String> {
    if count == 0 {
        return Ok(());
    }
    unsafe {
        let mut prev = POINT::default();
        GetCursorPos(&mut prev).map_err(|e| format!("GetCursorPos: {e}"))?;

        SetCursorPos(screen_x, screen_y).map_err(|e| {
            format!("SetCursorPos({screen_x},{screen_y}): {e} — cannot aim wheel at target window")
        })?;

        let mut scroll_ok = Ok(());
        for i in 0..count {
            let mi = MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta_per as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0usize,
            };
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi },
            };
            let n = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
            if n != 1 {
                scroll_ok = Err(format!("SendInput wheel failed (sent {n})"));
                break;
            }
            if i + 1 < count && inter_notch_ms > 0 {
                std::thread::sleep(Duration::from_millis(inter_notch_ms));
            }
        }

        let _ = SetCursorPos(prev.x, prev.y);
        scroll_ok
    }
}

/// Scroll the foreground window with the mouse wheel and capture the client area until the image
/// stops changing, `max_slices` is reached, or the foreground `HWND` changes.
#[cfg(windows)]
pub fn capture_scroll_slices(
    app: &AppHandle,
    max_slices: usize,
) -> Result<Vec<(std::path::PathBuf, CaptureMeta)>, String> {
    reset_scroll_capture_cancel();
    if max_slices == 0 {
        return Err("max_slices must be > 0".into());
    }

    // After each scroll burst, wait for the view to settle before capturing. 180ms was too tight
    // on slower-rendering apps (mid-scroll captures → OCR couldn't anchor reliably); 220ms is the
    // current sweet spot. Tunable via env.
    let scroll_delay_ms: u64 = std::env::var("SCOPE_SCROLL_DELAY_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(220);
    // Maximum wait for the user to release the hotkey's modifier keys before we either accept the
    // current state or synthesize a release. ~350ms covers nearly all real keypresses.
    let modifier_release_timeout_ms: u64 = std::env::var("SCOPE_MODIFIER_RELEASE_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(350);
    // Notches per slice (−120 each). ~3 was light, ~10 heavy; default ~6 balances overlap vs stride.
    let notches_per_slice: usize = std::env::var("SCOPE_SCROLL_NOTCHES_PER_SLICE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(6)
        .clamp(1, 60);
    let inter_notch_ms: u64 = std::env::var("SCOPE_SCROLL_INTER_NOTCH_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(12);
    // Legacy override: one SendInput with this total delta instead of notched bursts.
    let wheel_delta_override: Option<i32> = std::env::var("SCOPE_SCROLL_WHEEL_DELTA")
        .ok()
        .and_then(|s| s.parse().ok());
    let preflight_ms: u64 = std::env::var("SCOPE_SCROLL_PREFLIGHT_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    // Stop when consecutive captures match within this mean |Δ| on a 72×72 grayscale thumb (0–255).
    let end_mean_diff: f32 = std::env::var("SCOPE_SCROLL_END_MEAN_DIFF")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4.25_f32)
        .max(0.5_f32);

    unsafe {
        // Global hotkeys can briefly activate Scope or shift focus; give the OS a beat to settle.
        std::thread::sleep(Duration::from_millis(preflight_ms));

        // The hotkey that triggered this macro almost certainly involved Ctrl/Shift/Alt. If we
        // start firing wheel events before the user has lifted those keys, the foreground app
        // sees Ctrl+wheel (zoom) or Shift+wheel (horizontal scroll) instead of a normal scroll.
        wait_for_modifier_release(modifier_release_timeout_ms);

        let target = GetForegroundWindow();
        if target.0.is_null() {
            return Err("No foreground window".into());
        }

        let (left, top, w, h) = hwnd_client_rect_on_screen(target)?;
        let first = capture_slice_async(app, left, top, w, h)?;
        let mut prev_thumb = first.thumb.clone();
        // Pipelined slices: each holds a JoinHandle for the PNG write running in parallel.
        let mut pending: Vec<PendingSlice> = vec![first];

        for _ in 1..max_slices {
            if scroll_capture_should_stop() {
                break;
            }
            if !SetForegroundWindow(target).as_bool() {
                // Still attempt scroll — focus might already be correct.
            }
            let (wl, wt, ww, wh) = hwnd_client_rect_on_screen(target)?;
            let cx = wl + (ww as i32 / 2);
            let cy = wt + (wh as i32 / 2);
            if let Some(total) = wheel_delta_override {
                send_wheel_notches_at_screen_point(cx, cy, total, 1, 0)?;
            } else {
                send_wheel_notches_at_screen_point(
                    cx,
                    cy,
                    -WHEEL_NOTCH,
                    notches_per_slice,
                    inter_notch_ms,
                )?;
            }
            sleep_settle_while_watching_stop(scroll_delay_ms);
            let stop_after_this_slice = scroll_capture_should_stop();

            let now = GetForegroundWindow();
            if now != target {
                break;
            }

            let (left, top, w, h) = hwnd_client_rect_on_screen(target)?;
            let p = capture_slice_async(app, left, top, w, h)?;
            // The thumb is computed inline from the in-memory RGBA — no PNG re-decode needed.
            if visual_thumb_similar(&prev_thumb, &p.thumb, end_mean_diff) {
                // We hit EOF (or the view is otherwise visually identical). The PNG write for the
                // discarded slice is still in flight; clean it up on a background thread so the
                // capture loop can return immediately instead of paying the encode latency just
                // to delete a file we don't keep.
                let PendingSlice { path, save, .. } = p;
                std::thread::spawn(move || {
                    let _ = save.join();
                    let _ = fs::remove_file(&path);
                });
                break;
            }
            prev_thumb = p.thumb.clone();
            pending.push(p);
            if stop_after_this_slice {
                break;
            }
        }

        // PNG writes have been streaming in the background while we scrolled. Join them all so the
        // returned paths are guaranteed to be on disk before the AI call reads them.
        let mut out = Vec::with_capacity(pending.len());
        for p in pending {
            match p.save.join() {
                Ok(Ok(())) => out.push((p.path, p.meta)),
                Ok(Err(e)) => return Err(format!("capture png save: {e}")),
                Err(_) => return Err("capture png save thread panicked".to_string()),
            }
        }
        Ok(out)
    }
}

#[cfg(windows)]
fn slice_scroll_env() -> (usize, u64, Option<i32>, u64) {
    let notches_per_slice: usize = std::env::var("SCOPE_SCROLL_NOTCHES_PER_SLICE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(6)
        .clamp(1, 60);
    let inter_notch_ms: u64 = std::env::var("SCOPE_SCROLL_INTER_NOTCH_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(12);
    let wheel_delta_override: Option<i32> = std::env::var("SCOPE_SCROLL_WHEEL_DELTA")
        .ok()
        .and_then(|s| s.parse().ok());
    // Navigation moves (rewind / scroll-to-target / Shift+Enter step) don't need capture-grade
    // settle — the document just needs to land, no screenshot. Tunable via env, smaller default
    // than the capture loop's `SCOPE_SCROLL_DELAY_MS`.
    let navigate_delay_ms: u64 = std::env::var("SCOPE_SCROLL_NAVIGATE_DELAY_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(120);
    (
        notches_per_slice,
        inter_notch_ms,
        wheel_delta_override,
        navigate_delay_ms,
    )
}

/// Drive the wheel by `slice_count` slice-strides in `direction` (`-WHEEL_NOTCH` = content down, `+WHEEL_NOTCH` = up).
///
/// **Navigation only** (rewind / scroll-to-target / overlay step) — no capture between strides, so
/// we send everything in one burst and then wait a single settle. `inter_notch_ms` between
/// individual wheel events still gives apps a moment to digest each notch; bursting like this is
/// what the original capture loop also does for the per-slice step (one `send_wheel_notches_…`
/// call with `notches_per_slice` events).
#[cfg(windows)]
fn hwnd_for_slice_scroll(hwnd_override: Option<isize>) -> Option<HWND> {
    hwnd_override.filter(|&p| p != 0).map(|p| HWND(p as *mut _))
}

/// `hwnd_override`: when set, that window is brought to the foreground and wheel events are aimed at
/// its **client rect center**. Use this for overlay-driven navigation so a topmost overlay does not
/// intercept [`SendInput`](windows::Win32::UI::Input::KeyboardAndMouse::SendInput) wheel delivery
/// (the cursor hits the window under the point, not necessarily the focused window).
#[cfg(windows)]
fn scroll_n_slices(
    direction: i32,
    slice_count: usize,
    hwnd_override: Option<isize>,
) -> Result<(), String> {
    if slice_count == 0 {
        return Ok(());
    }
    let (notches_per_slice, inter_notch_ms, wheel_delta_override, navigate_delay_ms) =
        slice_scroll_env();
    let total_notches = notches_per_slice.saturating_mul(slice_count);
    let modifier_release_timeout_ms: u64 = std::env::var("SCOPE_MODIFIER_RELEASE_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(350);

    // Navigation is most commonly triggered by Shift+Enter on the overlay; if Shift is still held
    // when we send the wheel, the foreground app interprets it as horizontal scroll and the slice
    // navigation silently fails. Same hazard for any Ctrl-held trigger (becomes zoom).
    wait_for_modifier_release(modifier_release_timeout_ms);

    let focus_settle_ms: u64 = std::env::var("SCOPE_SCROLL_FOCUS_SETTLE_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(80);

    unsafe {
        let target = match hwnd_for_slice_scroll(hwnd_override) {
            Some(h) => {
                let _ = SetForegroundWindow(h);
                std::thread::sleep(Duration::from_millis(focus_settle_ms));
                h
            }
            None => {
                let fg = GetForegroundWindow();
                if fg.0.is_null() {
                    return Err("No foreground window".into());
                }
                fg
            }
        };
        if target.0.is_null() {
            return Err("No foreground window".into());
        }
        let (wl, wt, ww, wh) = hwnd_client_rect_on_screen(target)?;
        let cx = wl + (ww as i32 / 2);
        let cy = wt + (wh as i32 / 2);

        if let Some(total) = wheel_delta_override {
            for _ in 0..slice_count {
                send_wheel_notches_at_screen_point(cx, cy, total * direction.signum(), 1, 0)?;
            }
        } else {
            send_wheel_notches_at_screen_point(cx, cy, direction, total_notches, inter_notch_ms)?;
        }
    }

    // Single settle, grows slightly with stride count but capped — bigger jumps need a moment more
    // to repaint, but we don't want a 6-slice rewind to feel like 1.5s of dead time.
    let extra = 30_u64.saturating_mul((slice_count as u64).saturating_sub(1));
    let settle = navigate_delay_ms
        .saturating_add(extra)
        .clamp(navigate_delay_ms.min(80), 600);
    std::thread::sleep(Duration::from_millis(settle));
    Ok(())
}

/// Same wheel/env tuning as [`capture_scroll_slices`]: scroll **down** by `n` captured “slice” strides.
#[cfg(windows)]
pub fn scroll_n_slices_down_like_capture(_app: &AppHandle, n: usize) -> Result<(), String> {
    let _ = _app;
    scroll_n_slices(-WHEEL_NOTCH, n, None)
}

/// Like [`scroll_n_slices_down_like_capture`], but wheel events target `hwnd` (macro document).
#[cfg(windows)]
pub fn scroll_n_slices_down_like_capture_hwnd(
    _app: &AppHandle,
    hwnd: Option<isize>,
    n: usize,
) -> Result<(), String> {
    let _ = _app;
    scroll_n_slices(-WHEEL_NOTCH, n, hwnd)
}

/// Scroll **up** by `n` captured “slice” strides (positive wheel = content moves up).
#[cfg(windows)]
pub fn scroll_n_slices_up_like_capture(_app: &AppHandle, n: usize) -> Result<(), String> {
    let _ = _app;
    scroll_n_slices(WHEEL_NOTCH, n, None)
}

/// Like [`scroll_n_slices_up_like_capture`], but wheel events target `hwnd` (macro document).
#[cfg(windows)]
pub fn scroll_n_slices_up_like_capture_hwnd(
    _app: &AppHandle,
    hwnd: Option<isize>,
    n: usize,
) -> Result<(), String> {
    let _ = _app;
    scroll_n_slices(WHEEL_NOTCH, n, hwnd)
}

/// Convenience: one slice down. Wrapper kept for callers that step the overlay by one slice.
#[cfg(windows)]
#[allow(dead_code)]
pub fn scroll_down_one_slice_like_capture(app: &AppHandle) -> Result<(), String> {
    scroll_n_slices_down_like_capture(app, 1)
}

/// After [`capture_scroll_slices`], the viewport often ends at the **bottom** slice. Scroll **up**
/// so the first overlay step matches PNG slice 0 again (`(n - 1)` slice-strides upward).
///
/// We intentionally over-rewind by one slice: the document can't scroll above its top, so it's safe,
/// and it guarantees viewport == slice 0 even if the last capture slice was a partial one (shorter
/// than `notches_per_slice` worth of scroll).
#[cfg(windows)]
pub fn rewind_to_first_slice_after_capture(
    app: &AppHandle,
    capture_slice_count: usize,
) -> Result<(), String> {
    if capture_slice_count <= 1 {
        return Ok(());
    }
    // `(n-1)` to rewind, +1 extra to absorb a partial bottom slice; document top clamps it.
    let strides = capture_slice_count;
    scroll_n_slices_up_like_capture(app, strides)
}

/// Non-Windows: caller should not use scroll mode; included for symmetry.
#[cfg(not(windows))]
pub fn capture_scroll_slices(
    _app: &AppHandle,
    _max_slices: usize,
) -> Result<Vec<(std::path::PathBuf, CaptureMeta)>, String> {
    Err("Scroll capture is only available on Windows.".into())
}

#[cfg(not(windows))]
pub fn scroll_down_one_slice_like_capture(_app: &AppHandle) -> Result<(), String> {
    let _ = _app;
    Err("Scroll capture is only available on Windows.".into())
}

#[cfg(not(windows))]
pub fn scroll_n_slices_down_like_capture(_app: &AppHandle, _n: usize) -> Result<(), String> {
    let _ = _app;
    Err("Scroll capture is only available on Windows.".into())
}

#[cfg(not(windows))]
pub fn scroll_n_slices_up_like_capture(_app: &AppHandle, _n: usize) -> Result<(), String> {
    let _ = _app;
    Err("Scroll capture is only available on Windows.".into())
}

#[cfg(not(windows))]
pub fn rewind_to_first_slice_after_capture(_app: &AppHandle, _n: usize) -> Result<(), String> {
    let _ = _app;
    Ok(())
}
