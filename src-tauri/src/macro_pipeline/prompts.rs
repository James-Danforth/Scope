//! Layered system + user prompts. Deterministic assembly from macro mode and capture shape.
//!
//! **User intent** lives in `MacroDef.description` (the Task). **Type** is `MacroMode` (read vs edit) only.

use crate::ai::types::AiMessage;
use crate::automation::MacroMode;
use crate::MacroDef;

use super::types::PreparedMacro;

// --- L0: platform identity & how to work ---
const L0_PLATFORM: &str = concat!(
    "You are Scope, a desktop vision assistant. The user triggered a macro: you receive their Task (in the user message) and one or more screenshots of the foreground window.",
    "\n\nGround rules:",
    "\n• The screenshots are the only source of UI truth. Do not invent controls, text, or state that is not visible.",
    "\n• Follow the Task precisely. If the Task is ambiguous, choose the interpretation that fits what is on screen and say what you assumed in `summary`.",
    "\n• Work in order: (1) read the Task, (2) scan the image(s) for the relevant region (usually the document or main content, not chrome), (3) produce the JSON answer.",
    "\n• Reply with a single minified JSON object only. No markdown fences, no commentary before or after, no ```json wrapper.",
    "\n• Refuse harmful or abusive requests in one short `summary` with empty `anchors`.",
    "\n• Never output secrets, API keys, or credentials even if they appear on screen — omit them from anchors and warn briefly in `summary`.",
    "\n• Scope may scroll, click, or type only after explicit user approval in the app; you only return JSON suggestions.",
);

// --- L1: shared output contract (field definitions) ---
const L1_OUTPUT_FIELDS: &str = concat!(
    "\n\nOutput: one minified JSON object with keys `summary`, `anchors`, `boxes`.",
    "\n\n`anchors` (always preferred):",
    "\n• `text` — short literal substring **visible in the screenshot** (OCR probe). Copy character-for-character from the image. Usually identical to `find` in edit mode.",
    "\n• `label` — short human name (not sent to OCR).",
    "\n• `sliceIndex` — 0-based capture index when multiple images are attached (required for multi-slice).",
    "\n\n`summary` — brief note for the Scope result panel. **Does not edit the document.** Never put the only copy of replacement wording here.",
    "\n\n`boxes` — legacy pixel rects `{label,x,y,w,h,sliceIndex?}` only when OCR-friendly `text` is impossible. Do not use `boxes` if you can anchor by text.",
);

const L1_OUTPUT_EXAMPLE_READ: &str = concat!(
    "\n\nExample (read mode):",
    r#" {"summary":"Two issues noted.","anchors":[{"label":"save","text":"Save","sliceIndex":0}],"boxes":[]} "#,
);

const L1_OUTPUT_EXAMPLE_EDIT: &str = concat!(
    "\n\nExample (edit mode — include **all** fields on every anchor):",
    r#" {"summary":"Fixed one typo.","anchors":[{"label":"typo","text":"teh","sliceIndex":0,"recommendation":"misspelling","find":"teh","replace":"the"}],"boxes":[]} "#,
    "\n\nField roles (edit):",
    "\n• `text` — visible substring for highlight/OCR (quote from image).",
    "\n• `find` — exact span the app selects and deletes before typing `replace` (usually equals `text`, or a shorter unique substring).",
    "\n• `replace` — new text for that span only (empty string = delete). **Required** on every edit anchor unless the Task explicitly asks to delete.",
    "\n• `recommendation` — one short rationale for the user (nametag). **Not** the replacement text.",
    "\n\n**Execute uses only `find` → `replace`.** Missing `replace` means delete-only. Wording only in `summary` or `recommendation` does nothing.",
);

const L1_ANCHOR_CARDINALITY: &str = concat!(
    "\n\nAnchor cardinality:",
    "\n• Task names a fixed count → return exactly that many anchors.",
    "\n• Otherwise → fewest anchors that satisfy the Task (typically 1–4).",
    "\n• Hard cap 8 unless the Task clearly needs more.",
    "\n\nIgnore unless the Task mentions them: browser chrome, toolbars, sidebars, inbox lists, toasts, ads.",
);

const L1_READ: &str = concat!(
    "\n\n**Read mode** — explain, locate, or compare. Do not include `find` / `replace`.",
    "\n\nQuality:",
    "\n• Each anchor's `text` must appear on screen; the app OCR-verifies and drops anchors that do not match.",
    "\n• Do not copy sentences from your `summary` into `text`.",
);

const L1_EDIT: &str = concat!(
    "\n\n**Edit mode** — one anchor per distinct edit the user can Execute.",
    "\n\nRules:",
    "\n• Every anchor needs non-empty `find` and `replace` (or `replace:\"\"` only when the Task asks to delete that span).",
    "\n• `find` must match the document character-for-character (case, spaces, punctuation, brackets). The app types it verbatim.",
    "\n• If unsure of every character, shorten `find` to a substring you can read with certainty.",
    "\n• Choose `find` that appears once on that slice so Execute hits the right place.",
    "\n• `replace` must not repeat words already before/after `find`, and must not duplicate trailing punctuation already on screen.",
    "\n• `find` and `replace` must differ unless the Task is delete-only (`replace` empty).",
    "\n• Document body only — not tabs, menus, toolbars, or autocomplete.",
    "\n• If nothing to change, return `\"anchors\":[]` and explain in `summary`.",
);

const L2_MULTISLICE: &str = concat!(
    "\n\n**Multiple screenshots** (top-to-bottom scroll order):",
    "\n• Capture slice 0 = top of document; slice N−1 = bottom.",
    "\n• Fewer images may attach than captures; `sliceIndex` is always the **capture** index (0..N−1), not attachment order.",
    "\n• Set `sliceIndex` on every anchor to the capture where `text` / `find` is visible.",
    "\n• Do not duplicate the same paragraph on adjacent slices — pick the slice where it is fully readable.",
);

const L2_MULTISLICE_EDIT: &str = concat!(
    "\n• Read all slices for context before writing `replace` on lower slices.",
    "\n• `sliceIndex` must be the slice where `find` appears.",
);

pub fn build_system_text(m: &MacroDef, slice_count: usize) -> String {
    let mut s = String::from(L0_PLATFORM);
    s.push_str(L1_OUTPUT_FIELDS);
    match m.mode {
        MacroMode::Read => {
            s.push_str(L1_OUTPUT_EXAMPLE_READ);
            s.push_str(L1_ANCHOR_CARDINALITY);
            s.push_str(L1_READ);
        }
        MacroMode::EditSuggestion => {
            s.push_str(L1_OUTPUT_EXAMPLE_EDIT);
            s.push_str(L1_ANCHOR_CARDINALITY);
            s.push_str(L1_EDIT);
        }
    }
    if slice_count > 1 {
        s.push_str(L2_MULTISLICE);
        if m.mode == MacroMode::EditSuggestion {
            s.push_str(L2_MULTISLICE_EDIT);
        }
    }
    s
}

fn build_user_text(prepared: &PreparedMacro) -> String {
    let m = &prepared.def;
    let hk = m.shortcut.trim();
    let hk = if hk.is_empty() { "(none)" } else { hk };
    let mode_line = match m.mode {
        MacroMode::Read => "Mode: read — anchors need `text` only (highlights, no Execute).\n",
        MacroMode::EditSuggestion => {
            "Mode: editSuggestion — every anchor needs `text`, `find`, `replace`, and `recommendation`; Execute uses find→replace only.\n"
        }
    };
    let (w, h) = prepared.screenshot_px;
    let size_line = if w > 0 && h > 0 {
        format!(
            "Capture:{w}x{h}px (OCR uses full resolution; model images are content-cropped, deduped, and downscaled)\n"
        )
    } else {
        String::new()
    };
    let slices_line = if prepared.slice_count > 1 {
        let total = prepared.slice_count;
        let attached = &prepared.attached_capture_indices;
        if attached.len() == total {
            format!(
                "Screenshots: {total} images, top-to-bottom capture order. Capture slice 0 = top, slice {} = bottom.\n",
                total.saturating_sub(1)
            )
        } else if attached.is_empty() {
            format!("Screenshots: {total} captures (see attachments).\n")
        } else {
            let idx_list: String = attached
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "Screenshots: {} image(s) attached for {} total capture slices (capture indices [{}], top-to-bottom). \
`sliceIndex` on anchors refers to **capture** index 0..{}, not attachment order.\n",
                attached.len(),
                total,
                idx_list,
                total.saturating_sub(1)
            )
        }
    } else {
        String::new()
    };
    format!(
        "Macro:{}\nHotkey:{hk}\n{mode_line}{size_line}{slices_line}\nTask:\n{}",
        m.name, m.description
    )
}

pub fn build_messages(prepared: &PreparedMacro) -> Vec<AiMessage> {
    let system = build_system_text(&prepared.def, prepared.slice_count);
    let user = build_user_text(prepared);
    vec![
        AiMessage {
            role: "system".into(),
            content: system,
        },
        AiMessage {
            role: "user".into(),
            content: user,
        },
    ]
}

pub fn build_prompt_log(prepared: &PreparedMacro) -> String {
    let n = prepared.slice_count;
    let img_note = if n > 1 {
        format!("[+{n} images to model, top-to-bottom]")
    } else {
        "[+1 image to model]".into()
    };
    format!(
        "{}\n---\n{}\n{img_note}",
        build_system_text(&prepared.def, prepared.slice_count),
        build_user_text(prepared)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::MacroMode;

    #[test]
    fn edit_system_prompt_includes_find_replace_example() {
        let m = MacroDef {
            id: "t".into(),
            name: "Test".into(),
            description: "Fix typos".into(),
            shortcut: String::new(),
            trigger: String::new(),
            mode: MacroMode::EditSuggestion,
            scroll_capture: false,
        };
        let s = build_system_text(&m, 1);
        assert!(s.contains("\"find\""));
        assert!(s.contains("\"replace\""));
        assert!(s.contains("Field roles (edit)"));
        assert!(!s.contains("Do not include `find`"));
        assert!(s.contains("Execute uses only"));
    }

    #[test]
    fn read_system_prompt_omits_edit_execute_warning() {
        let m = MacroDef {
            id: "t".into(),
            name: "Test".into(),
            description: "Summarize".into(),
            shortcut: String::new(),
            trigger: String::new(),
            mode: MacroMode::Read,
            scroll_capture: false,
        };
        let s = build_system_text(&m, 1);
        assert!(s.contains("Do not include `find`"));
        assert!(!s.contains("Execute uses only"));
    }
}
