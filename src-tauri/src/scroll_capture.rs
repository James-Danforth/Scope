//! Autoscroll the foreground window with `SendInput` (wheel) and capture vertical slices as PNGs.

use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::Duration;

use image::imageops::FilterType;
use tauri::AppHandle;

use crate::{capture_rect_png, hwnd_client_rect_on_screen, CaptureMeta};

#[cfg(windows)]
use windows::Win32::Foundation::POINT;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, SetCursorPos, SetForegroundWindow,
};

fn hash_png_file(path: &Path) -> Result<u64, String> {
    let bytes = fs::read(path).map_err(|e| format!("read capture for hash: {e}"))?;
    let take = bytes.len().min(256 * 1024);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes[..take].hash(&mut hasher);
    bytes.len().hash(&mut hasher);
    Ok(hasher.finish())
}

/// Small grayscale thumb for “did the view change?” — avoids missing EOF when PNG bytes differ slightly
/// (animations, timers, subpixel) but the scrolled content is unchanged.
fn visual_thumb_fingerprint(path: &Path) -> Result<Vec<u8>, String> {
    const W: u32 = 72;
    const H: u32 = 72;

    let img = image::open(path)
        .map_err(|e| format!("open capture for visual fingerprint: {e}"))?
        .into_rgba8();
    let thumb = image::imageops::resize(&img, W, H, FilterType::Triangle);
    let mut out = Vec::with_capacity((W * H) as usize);
    for p in thumb.pixels() {
        let c = p.0;
        let y = ((c[0] as u32 * 299 + c[1] as u32 * 587 + c[2] as u32 * 114) / 1000) as u8;
        out.push(y);
    }
    Ok(out)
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
pub fn capture_scroll_slices(app: &AppHandle, max_slices: usize) -> Result<Vec<(std::path::PathBuf, CaptureMeta)>, String> {
    if max_slices == 0 {
        return Err("max_slices must be > 0".into());
    }

    // After each scroll burst, wait for the view to settle before capturing.
    let scroll_delay_ms: u64 = std::env::var("SCOPE_SCROLL_DELAY_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(280);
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
        .unwrap_or(120);
    // Stop when consecutive captures match within this mean |Δ| on a 72×72 grayscale thumb (0–255).
    let end_mean_diff: f32 = std::env::var("SCOPE_SCROLL_END_MEAN_DIFF")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4.25_f32)
        .max(0.5_f32);

    unsafe {
        // Global hotkeys can briefly activate Scope or shift focus; give the OS a beat to settle.
        std::thread::sleep(Duration::from_millis(preflight_ms));

        let target = GetForegroundWindow();
        if target.0.is_null() {
            return Err("No foreground window".into());
        }

        let (left, top, w, h) = hwnd_client_rect_on_screen(target)?;
        let (path, meta) = capture_rect_png(app, left, top, w, h)?;
        let mut prev_hash = hash_png_file(&path)?;
        let mut prev_thumb = visual_thumb_fingerprint(&path)?;
        let mut out = vec![(path, meta)];

        for _ in 1..max_slices {
            if !SetForegroundWindow(target).as_bool() {
                // Still attempt scroll — focus might already be correct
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
            std::thread::sleep(Duration::from_millis(scroll_delay_ms));

            let now = GetForegroundWindow();
            if now != target {
                break;
            }

            let (left, top, w, h) = hwnd_client_rect_on_screen(target)?;
            let (path, meta) = capture_rect_png(app, left, top, w, h)?;
            let h2 = hash_png_file(&path)?;
            let thumb2 = visual_thumb_fingerprint(&path)?;
            let visually_stuck =
                visual_thumb_similar(&prev_thumb, &thumb2, end_mean_diff);
            if h2 == prev_hash || visually_stuck {
                let _ = fs::remove_file(&path);
                break;
            }
            prev_hash = h2;
            prev_thumb = thumb2;
            out.push((path, meta));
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
    let scroll_delay_ms: u64 = std::env::var("SCOPE_SCROLL_DELAY_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(280);
    (
        notches_per_slice,
        inter_notch_ms,
        wheel_delta_override,
        scroll_delay_ms,
    )
}

/// Drive the wheel by `slice_count` slice-strides in `direction` (`-WHEEL_NOTCH` = content down, `+WHEEL_NOTCH` = up).
///
/// Each slice is emitted as its **own** burst followed by `scroll_delay_ms` of settle time, matching
/// [`capture_scroll_slices`] exactly. Bursting all `N * notches_per_slice` events at once works for
/// some apps but many coalesce rapid wheel events into a single, smaller scroll — so we mirror the
/// capture loop so the overlay viewport tracks the captured slices reliably.
#[cfg(windows)]
fn scroll_n_slices(direction: i32, slice_count: usize) -> Result<(), String> {
    if slice_count == 0 {
        return Ok(());
    }
    let (notches_per_slice, inter_notch_ms, wheel_delta_override, scroll_delay_ms) =
        slice_scroll_env();

    unsafe {
        let target = GetForegroundWindow();
        if target.0.is_null() {
            return Err("No foreground window".into());
        }

        for stride in 0..slice_count {
            let (wl, wt, ww, wh) = hwnd_client_rect_on_screen(target)?;
            let cx = wl + (ww as i32 / 2);
            let cy = wt + (wh as i32 / 2);
            let _ = SetForegroundWindow(target);

            if let Some(total) = wheel_delta_override {
                send_wheel_notches_at_screen_point(cx, cy, total * direction.signum(), 1, 0)?;
            } else {
                send_wheel_notches_at_screen_point(
                    cx,
                    cy,
                    direction,
                    notches_per_slice,
                    inter_notch_ms,
                )?;
            }

            // Per-slice settle so the next burst targets the freshly-scrolled view (and apps that
            // coalesce don't merge two strides into one).
            let settle = if stride + 1 < slice_count {
                scroll_delay_ms
            } else {
                scroll_delay_ms.max(120)
            };
            std::thread::sleep(Duration::from_millis(settle));
        }
    }
    Ok(())
}

/// Same wheel/env tuning as [`capture_scroll_slices`]: scroll **down** by `n` captured “slice” strides.
#[cfg(windows)]
pub fn scroll_n_slices_down_like_capture(_app: &AppHandle, n: usize) -> Result<(), String> {
    let _ = _app;
    scroll_n_slices(-WHEEL_NOTCH, n)
}

/// Scroll **up** by `n` captured “slice” strides (positive wheel = content moves up).
#[cfg(windows)]
pub fn scroll_n_slices_up_like_capture(_app: &AppHandle, n: usize) -> Result<(), String> {
    let _ = _app;
    scroll_n_slices(WHEEL_NOTCH, n)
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
pub fn capture_scroll_slices(_app: &AppHandle, _max_slices: usize) -> Result<Vec<(std::path::PathBuf, CaptureMeta)>, String> {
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
