//! Macro hotkey → Gemini: **system** holds output contract and guardrails; **user** is only macro context + the macro author's plain Task text.

use crate::ai::types::AiMessage;
use crate::MacroDef;

/// All output-shape and behavior rules stay here—not in each macro `description`.
const SYSTEM_GUARD: &str = concat!(
    "Scope desktop assistant (vision macro). Follow the user's Task exactly; screenshot is the only UI truth.",
    "\nSafety: No secrets/tokens; refuse harmful requests briefly.",
    "\nReply: Plain text JSON only — no markdown fences, no prose before or after.",
    "\n\nRequired JSON shape (minified, single object):",
    r#" {"summary":"...","anchors":[{"label":"...","text":"..."}],"boxes":[]} "#,
    "\nPrimary field `anchors`: the app OCR-matches each `text` on the PNG and draws a box.",
    "\n• Each anchor `text` must be short wording that literally appears on screen (titles, captions, buttons) so OCR can find it.",
    "\n• Cardinality (critical): obey the user's Task.",
    "\n  – If they request a fixed count (two, both, top three, numbered list, every item, etc.) → return exactly that many anchors for those targets. No extras.",
    "\n  – Otherwise → the fewest anchors that answer the Task (normally ≤4). Never add highlights for unrelated visible UI.",
    "\n  – One anchor per distinct target. Hard cap 8 anchors only when the Task clearly implies listing many.",
    "\n`summary`: short; labels short; summary ≤280 characters.",
    "\nLegacy `boxes`: optional pixel rects {label,x,y,w,h} top-left + size on the screenshot grid; use only when you omit anchors. Prefer anchors.",
);

fn user_lines(m: &MacroDef, screenshot_px: Option<(u32, u32)>) -> String {
    let hk = m.shortcut.trim();
    let hk = if hk.is_empty() { "(none)" } else { hk };
    let size_line = if let Some((w, h)) = screenshot_px {
        format!("Screenshot:{w}x{h}px\n")
    } else {
        String::new()
    };
    format!(
        "Macro:{}\nHotkey:{hk}\n{size_line}\nTask:\n{}",
        m.name, m.description
    )
}

pub fn build_macro_flow_messages(m: &MacroDef, screenshot_px: Option<(u32, u32)>) -> Vec<AiMessage> {
    vec![
        AiMessage {
            role: "system".into(),
            content: SYSTEM_GUARD.to_string(),
        },
        AiMessage {
            role: "user".into(),
            content: user_lines(m, screenshot_px),
        },
    ]
}

/// Log string (no base64): system + user; PNG is always attached on the real request path.
pub fn full_prompt_for_log(m: &MacroDef, screenshot_px: Option<(u32, u32)>) -> String {
    let u = user_lines(m, screenshot_px);
    format!("{SYSTEM_GUARD}\n---\n{u}\n[+1 PNG to model]")
}
