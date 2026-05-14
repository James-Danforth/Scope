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
    "\n`summary`: main explanation for **read** macros (shown in the app's top-right result panel); keep concise (≤280 characters when possible). If `summary` is empty, non-empty per-anchor `recommendation` text is shown there instead — use `summary` and/or `recommendation` so the user always sees your rationale.",
    "\nLegacy `boxes`: optional pixel rects {label,x,y,w,h} top-left + size on the screenshot grid; use only when you omit anchors. Prefer anchors.",
    "\n\nNon-read automation: The Scope app requires explicit user approval before any scroll-for-capture, click, or text injection. The model does not perform those actions by itself.",
);

/// When more than one screenshot is attached (scroll capture): tell the model to tag which image each item belongs to.
const SYSTEM_GUARD_MULTISLICE: &str = concat!(
    "\n\n**Multiple screenshots** are attached in **top-to-bottom scroll order** (same window).",
    "\n• Image **slice 0** is the topmost PNG; **slice 1** is the next scroll position downward; increment through **slice N−1**.",
    "\n• Treat each PNG as an independent pixel grid: legacy `boxes[]` `x,y,w,h` are measured **inside the PNG named by `sliceIndex`** (not concatenated across slices).",
    "\n• On every `anchors[]` item, include **`sliceIndex`** (0-based) for the PNG whose visible content contains `text`. Required whenever you can tell which slice — saves an OCR scan and prevents picking the wrong duplicate.",
    "\n• Every legacy `boxes[]` item **must** include `sliceIndex` in multi-slice replies. Omitting it defaults to **0** (the top PNG), which is almost always wrong for content lower in the scroll.",
    "\n• Multi-slice example: ",
    r#"{"summary":"...","anchors":[{"label":"Step 2 title","text":"Connect account","sliceIndex":1},{"label":"Footer note","text":"Privacy policy","sliceIndex":3}],"boxes":[]}"#,
);

/// Additional guardrails when the macro is in edit-suggestion mode (nametags + find/replace — execution still user-gated in the app).
const SYSTEM_GUARD_EDIT_APPEND: &str = concat!(
    "\n\nThis macro is configured for **edit suggestions** (recommendation nametags + Execute via find/replace).",
    "\nExtend anchors when proposing edits: include stable JSON fields `recommendation` (short), `find`, `replace` per anchor (literal match v1).",
    "\n• `find` and `text` must match the document **character-for-character** — same brackets, digits, casing, spacing, and punctuation, in the same order. The host app types `find` verbatim and locates it by substring search, so any glyph that doesn't actually appear on the page (e.g. writing `[Replace this] 2)` when the document has `[Replace this 2]`) causes the edit to silently skip. When you're not 100% confident of the exact characters (smart vs straight quotes, `[` vs `(`, where a digit lives), **shorten the substring** to a portion you can read with certainty rather than guessing the rest. Pick wording that occurs exactly once on the screen so the replace targets the right span.",
    "\n• `replace` is an **in-place substitution** that goes where `find` is — the runtime keeps every character before and after `find` untouched and inserts `replace` between them. Mentally substitute and re-read the result: it must form a clean, non-duplicated continuation of the existing text. Specifically: do NOT restate the words/phrase that already sits immediately before the placeholder (e.g. if the line is `Line two of padding text. [Replace this]`, do not start `replace` with `Line two of padding text.` again), do NOT echo trailing punctuation that's already after `find`, and do NOT terminate the surrounding sentence on the model's behalf if it already ends elsewhere. Empty `replace` = delete the `find` span.",
    "\n• **Use the document's context.** Before writing `replace`, read the visible paragraphs around `find` (and in adjacent slices, when present) and infer the document's topic, tone, voice, formatting (bullets, sentence case, code, etc.), and any pattern the author is following. Replacements must read as natural continuations of that document — same subject matter, same register, same style — not as generic markers. Do NOT emit placeholder strings like `REPLACED_ONE`, `PLACEHOLDER`, `TODO`, `LOREM_IPSUM`, `<text>`, `XXX`, etc. unless the user's Task explicitly asks for placeholders. When context is genuinely ambiguous, derive `replace` from the document's overall subject rather than inventing unrelated content.",
    "\n• Skip browser / IDE / app chrome: tab strips, toolbars, menus, side panels, scrollbars, status bars, breadcrumbs, file-tree entries, notification badges, autocomplete dropdowns, browser tab titles (e.g. **Copilot**, **New Tab**, file names like `lib.rs`). Edits live inside the document area only.",
    "\n• Only suggest an edit when there is a concrete change to make (typo, broken sentence, placeholder, obvious factual fix, requested swap). If nothing in the document body matches the Task, return an empty `anchors` array with a one-line `summary` explaining what you looked for.",
    "\nThe user must approve every non-read action in the app; never imply changes were applied automatically.",
);

const SYSTEM_GUARD_MULTISLICE_EDIT: &str = concat!(
    "\n• In edit mode with multiple slices: `sliceIndex` **must** be the PNG that visibly contains the `find` text (not a nearby slice). The app scrolls the document back to that slice before clicking, so an incorrect `sliceIndex` types into the wrong place.",
    "\n• Multiple slices mean **more document context**, not less. Read all attached slices before writing any `replace` — earlier slices (the document's intro / heading / topic) usually dictate tone and subject for replacements that live further down. Match that established context.",
    "\n• Multi-slice edit example: ",
    r#"{"summary":"Two typo fixes.","anchors":[{"label":"Greeting","text":"Helo world","sliceIndex":1,"recommendation":"Typo: hello","find":"Helo world","replace":"Hello world"},{"label":"Sign-off","text":"Thnaks!","sliceIndex":3,"recommendation":"Typo: thanks","find":"Thnaks!","replace":"Thanks!"}],"boxes":[]}"#,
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
Slice 0 = top PNG, slice {last} = bottom PNG. \
Set `sliceIndex` on every anchor / box to the PNG that visibly contains it.\n",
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
    format!(
        "{}\n---\n{u}\n{img_note}",
        build_system_guard(m, slice_count)
    )
}
