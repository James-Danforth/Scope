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

// --- L1: shared output contract ---
const L1_OUTPUT_CONTRACT: &str = concat!(
    "\n\nOutput JSON (one object, minified):",
    r#" {"summary":"...","anchors":[{"label":"...","text":"..."}],"boxes":[]} "#,
    "\n\n`anchors` (preferred): each item highlights something on screen.",
    "\n• `text` — a **short literal substring already visible in the attached screenshot** (button, heading, label). Copy it character-for-character from the image. This is **not** part of your answer: do not write `summary` text here, do not paraphrase, do not invent. The app OCR-verifies every anchor against the capture before highlighting; text that is not on screen is removed.",
    "\n• `label` — short human name for the highlight (not shown as OCR input).",
    "\n• `sliceIndex` — required when multiple images are attached (see multi-slice section).",
    "\n\n`summary` — your main answer for the **Scope result panel** (a separate UI the screenshots do not include). Write freely here. **Do not reuse `summary` sentences as `anchors[].text`.** Anchors and summary are independent: summary explains; anchors only quote visible pixels.",
    "\n\n`boxes` (legacy): pixel rects `{label,x,y,w,h}` on the screenshot grid. Use only if you cannot provide OCR-friendly `text`. Prefer `anchors`.",
);

// --- L1: read mode ---
const L1_READ: &str = concat!(
    "\n\n**Read mode** — explain, locate, or compare; do not propose find/replace unless the Task explicitly asks.",
    "\n\nAnchor cardinality (obey the Task):",
    "\n• Task names a fixed count (two, both, top three, every item, …) → return exactly that many anchors for those targets.",
    "\n• Otherwise → the **fewest** anchors that substantiate your `summary` (typically 1–4). One anchor per distinct target.",
    "\n• Hard cap 8 anchors unless the Task clearly requires listing many items.",
    "\n\nWhat to ignore unless the Task mentions it: browser tabs and URL bar, IDE sidebars and file trees, inbox lists, toolbars, menus, notification toasts, ads, scrollbars, status bars.",
    "\n\nQuality:",
    "\n• Each anchor must cite **visible** UI that backs up your `summary` — but `text` must still be copied from the image, not from what you wrote in `summary`.",
    "\n• Do not highlight decorative or unrelated UI just because it is visible.",
    "\n• `summary` explains; `anchors[].text` only **points at** visible UI. If you cannot quote exact on-screen words, omit that anchor.",
);

// --- L1: edit mode (appended on top of shared contract; read-mode cardinality still applies) ---
const L1_EDIT: &str = concat!(
    "\n\n**Edit mode** — suggest literal find/replace edits the user may Execute after approval.",
    "\n\nPer anchor, also include:",
    "\n• `recommendation` — short rationale (nametag above the highlight).",
    "\n• `find` — exact characters to select in the document (usually same as `text` or a unique substring of it).",
    "\n• `replace` — text that replaces **only** the `find` span; surrounding text before and after stays untouched.",
    "\n\nLiteral match rules (critical):",
    "\n• `find` must match the document character-for-character: brackets, digits, spaces, quotes, and casing exactly as shown. The app types `find` verbatim.",
    "\n• If you are not certain of every character, **shorten** `find` to a substring you can read with certainty rather than guessing.",
    "\n• Pick `find` text that occurs once in the document body on that slice so Execute hits the right place.",
    "\n\n`replace` rules:",
    "\n• Do not repeat words already immediately before or after `find`.",
    "\n• Do not echo trailing punctuation that already follows `find`.",
    "\n• Empty `replace` means delete the `find` span.",
    "\n• Do not use placeholder tokens (`TODO`, `REPLACED`, `LOREM`, `<text>`, etc.) unless the Task asks for placeholders.",
    "\n• Read paragraphs around `find` (and earlier slices) and match the document's topic, tone, and formatting.",
    "\n\nScope:",
    "\n• Edits apply in the **document/content area** only — not tabs, toolbars, menus, file trees, or autocomplete popups.",
    "\n• Only propose an edit when there is a concrete change (typo, grammar, placeholder, factual fix, requested rewrite).",
    "\n• If nothing in the document matches the Task, return `\"anchors\":[]` and explain in `summary`.",
    "\n• At most 8 edit anchors unless the Task requests more.",
);

// --- L2: multi-slice ---
const L2_MULTISLICE: &str = concat!(
    "\n\n**Multiple screenshots** — attached in top-to-bottom scroll order (same window).",
    "\n• **Capture slice** index 0 = top of the document; index N−1 = bottom (full scroll capture).",
    "\n• Fewer images may be attached than captures (near-duplicates omitted); `sliceIndex` always refers to **capture** index, not attachment order.",
    "\n• Each PNG has its own pixel grid. Legacy `boxes` coordinates are relative to the slice named by `sliceIndex`.",
    "\n• Set `sliceIndex` on every anchor/box to the capture that **visibly contains** that `text`. Wrong slice → wrong highlight or wrong Execute target.",
    "\n• Adjacent slices may overlap. Do not anchor the same paragraph twice — choose the slice where it is fully readable.",
);

const L2_MULTISLICE_EDIT: &str = concat!(
    "\n• Before writing any `replace`, read all slices for document context (intro/title often sets tone for later edits).",
    "\n• `sliceIndex` must be the slice where `find` appears; the app scrolls there before typing.",
);

pub fn build_system_text(m: &MacroDef, slice_count: usize) -> String {
    let mut s = String::from(L0_PLATFORM);
    s.push_str(L1_OUTPUT_CONTRACT);
    s.push_str(L1_READ);
    if m.mode == MacroMode::EditSuggestion {
        s.push_str(L1_EDIT);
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
        "Macro:{}\nHotkey:{hk}\n{size_line}{slices_line}\nTask:\n{}",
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
