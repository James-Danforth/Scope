//! User-consent gates and safety checks for any automation beyond **read-only** capture + overlay.
//! Every non-read action must pass `try_consume_approval` after the user mints a one-shot token in the UI.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;

/// How the macro intends to be used downstream (drives system prompt shape and future Execute UI).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MacroMode {
    #[default]
    Read,
    EditSuggestion,
}

/// Planned atomic write-capable operations — all except [`ReadCaptureOnly`] require prior user approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutomationActionKind {
    ReadCaptureOnly,
    ScrollForRead,
    MouseClick,
    KeyboardInject,
    ClipboardWrite,
    FindReplaceApply,
}

impl AutomationActionKind {
    /// Whether this action may run without minting a write token (read path only).
    /// `ScrollForRead` is scrolling only to capture pixels — no user write — so no token.
    pub fn requires_write_approval(self) -> bool {
        !matches!(
            self,
            AutomationActionKind::ReadCaptureOnly | AutomationActionKind::ScrollForRead
        )
    }
}

/// Validates that a physical screen point lies inside an **expanded** OCR/highlight rectangle (policy hook).
#[allow(dead_code)] // Called when mouse/click automation is wired to OCR bounds.
pub fn click_allowed_in_overlay_rect(
    screen_x: i32,
    screen_y: i32,
    rect_screen_left: i32,
    rect_screen_top: i32,
    rect_width: u32,
    rect_height: u32,
    padding_px: i32,
) -> Result<(), String> {
    let r = i64::from(rect_width) + 2 * i64::from(padding_px);
    let b = i64::from(rect_height) + 2 * i64::from(padding_px);
    let xl = i64::from(rect_screen_left) - i64::from(padding_px);
    let yt = i64::from(rect_screen_top) - i64::from(padding_px);
    let xr = xl + r.max(0);
    let yb = yt + b.max(0);
    let x = i64::from(screen_x);
    let y = i64::from(screen_y);
    if x >= xl && x <= xr && y >= yt && y <= yb {
        Ok(())
    } else {
        Err(format!(
            "click ({screen_x},{screen_y}) is outside allowed highlight bounds (policy)"
        ))
    }
}

const TOKEN_TTL: Duration = Duration::from_secs(120);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteApprovalIssued {
    pub token: String,
    pub expires_in_secs: u64,
}

struct OutstandingToken {
    token: String,
    issued_at: Instant,
}

#[derive(Default)]
pub struct WriteApprovalGate(Mutex<Option<OutstandingToken>>);

impl WriteApprovalGate {
    /// Call from the UI **only after** an explicit Approve click (e.g. “Allow this scroll” / “Apply edit”).
    pub fn mint(&self) -> Result<WriteApprovalIssued, String> {
        let mut bytes = [0u8; 32];
        getrandom::getrandom(&mut bytes).map_err(|e| format!("random: {e}"))?;
        let token = base64::Engine::encode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            bytes.as_slice(),
        );
        let mut g = self
            .0
            .lock()
            .map_err(|_| "approval lock poisoned".to_string())?;
        *g = Some(OutstandingToken {
            token: token.clone(),
            issued_at: Instant::now(),
        });
        Ok(WriteApprovalIssued {
            token,
            expires_in_secs: TOKEN_TTL.as_secs(),
        })
    }

    /// Validates one-shot token, TTL, and that the action is expected kind; consumes the token.
    pub fn try_consume(&self, token: &str, kind: AutomationActionKind) -> Result<(), String> {
        if matches!(
            kind,
            AutomationActionKind::ReadCaptureOnly | AutomationActionKind::ScrollForRead
        ) {
            return Ok(());
        }
        let mut g = self
            .0
            .lock()
            .map_err(|_| "approval lock poisoned".to_string())?;
        let Some(out) = g.take() else {
            return Err("No write approval — the user must click Approve first.".to_string());
        };
        if out.issued_at.elapsed() > TOKEN_TTL {
            return Err("Write approval expired — approve again.".to_string());
        }
        if out.token != token {
            *g = Some(out);
            return Err("Invalid approval token.".to_string());
        }
        Ok(())
    }

    /// Revoke any outstanding token (e.g. user cancelled in UI).
    pub fn revoke(&self) {
        if let Ok(mut g) = self.0.lock() {
            *g = None;
        }
    }
}
