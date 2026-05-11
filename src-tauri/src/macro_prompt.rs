//! Macro hotkey → Gemini: **system** holds output contract and guardrails; **user** is only macro context + the macro author's plain Task text.

use crate::ai::types::AiMessage;
use crate::automation::MacroMode;
use crate::MacroDef;

/// Read-only vision macro (capture + optional highlights; no write/execute contract).
const SYSTEM_GUARD_READ: &str = concat!(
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
    "\n\nNon-read automation: The Scope app requires explicit user approval before any scroll-for-capture, click, or text injection. The model does not perform those actions by itself.",
);

/// When more than one screenshot is attached (scroll capture): tell the model to tag which image each item belongs to.
const SYSTEM_GUARD_MULTISLICE: &str = concat!(
    "\n\n**Multiple screenshots** are attached in **top-to-bottom scroll order** (same window).",
    "\n• Image **slice 0** is the topmost PNG; **slice 1** is the next scroll position downward; increment through **slice N−1**.",
    "\n• Every `anchors[]` item may include **`sliceIndex`** (0-based) — the image that contains `text` / the edit target.",
    "\n• Every legacy `boxes[]` item must include **`sliceIndex`** when more than one image is provided (which PNG the `x,y,w,h` coordinates refer to).",
    "\n• Prefer setting `sliceIndex` whenever the target is unambiguous so OCR and overlays use the correct slice.",
);

/// Additional guardrails when the macro is in edit-suggestion mode (nametags + find/replace — execution still user-gated in the app).
const SYSTEM_GUARD_EDIT_APPEND: &str = concat!(
    "\n\nThis macro is configured for **edit suggestions** (future: recommendation nametags + optional Execute).",
    "\nExtend anchors when proposing edits: include stable JSON fields `recommendation` (short), `find`, `replace` per anchor (literal match v1).",
    "\nThe user must approve every non-read action in the app; never imply changes were applied automatically.",
);

const SYSTEM_GUARD_MULTISLICE_EDIT: &str = concat!(
    "\n• In edit mode with multiple slices, **`sliceIndex` must match the image where `find` appears** (the text to edit).",
);

fn build_system_guard(m: &MacroDef, slice_count: Option<usize>) -> String {
    let mut s = SYSTEM_GUARD_READ.to_string();
    if m.mode == MacroMode::EditSuggestion {
        s.push_str(SYSTEM_GUARD_EDIT_APPEND);
    }
    if matches!(slice_count, Some(n) if n > 1) {
        s.push_str(SYSTEM_GUARD_MULTISLICE);
        if m.mode == MacroMode::EditSuggestion {
            s.push_str(SYSTEM_GUARD_MULTISLICE_EDIT);
        }
    }
    s
}

fn user_lines(
    m: &MacroDef,
    screenshot_px: Option<(u32, u32)>,
    slice_count: Option<usize>,
) -> String {
    let hk = m.shortcut.trim();
    let hk = if hk.is_empty() { "(none)" } else { hk };
    let size_line = if let Some((w, h)) = screenshot_px {
        format!("Screenshot:{w}x{h}px\n")
    } else {
        String::new()
    };
    let slices_line = match slice_count {
        Some(n) if n > 1 => format!(
            "Screenshots: {n} PNGs in top-to-bottom scroll order (same foreground window). \
Use sliceIndex 0..={last} on anchors and boxes.\n",
            last = n.saturating_sub(1),
        ),
        _ => String::new(),
    };
    format!(
        "Macro:{}\nHotkey:{hk}\n{size_line}{slices_line}\nTask:\n{}",
        m.name, m.description
    )
}

pub fn build_macro_flow_messages(
    m: &MacroDef,
    screenshot_px: Option<(u32, u32)>,
    slice_count: Option<usize>,
) -> Vec<AiMessage> {
    let system = build_system_guard(m, slice_count);
    vec![
        AiMessage {
            role: "system".into(),
            content: system,
        },
        AiMessage {
            role: "user".into(),
            content: user_lines(m, screenshot_px, slice_count),
        },
    ]
}

/// Log string (no base64): system + user; PNG is always attached on the real request path.
pub fn full_prompt_for_log(
    m: &MacroDef,
    screenshot_px: Option<(u32, u32)>,
    slice_count: Option<usize>,
) -> String {
    let u = user_lines(m, screenshot_px, slice_count);
    let n = slice_count.unwrap_or(1);
    let img_note = if n > 1 {
        format!("[+{n} PNGs to model, top-to-bottom order]")
    } else {
        "[+1 PNG to model]".into()
    };
    format!("{}\n---\n{u}\n{img_note}", build_system_guard(m, slice_count))
}
