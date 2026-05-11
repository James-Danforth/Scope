# Macro automation plan: autoscroll, multi-capture, edit suggestions, and execute

This document turns the product direction (“read a long doc, summarize or suggest edits, optionally apply”) into an implementable architecture. It complements `docs/vision.md`, `docs/roadmap.md`, and the current overlay + OCR anchor pipeline in the app.

## 1. Goals

| Capability | User-visible outcome |
| ------------ | -------------------- |
| **Segmented read** | Long canvases (Google Docs, web mail, Notion, etc.) are traversed in chunks; each chunk is captured and can be sent to the model. |
| **Structured response** | Highlights stay grounded in pixels/OCR; **edit macros** also return a **short recommendation** shown as a small callout (nametag) above each box. |
| **Execute (opt-in)** | For **editSuggestion**-class macros only: user confirms **Execute**; Scope applies a constrained **find-and-replace** semantics on text inside the targeted region (see §6). |
| **Summarize-only** | No Execute path; optional single-viewport or multi-viewport summary without replacement ops. |

Non-goals for first ship of Execute: silent full-document rewriting, cross-app automation without foreground consent, or bypassing app undo stacks where we cannot observe them.

## 2. Macro taxonomy (product + technical)

### 2.a Implemented in-repo (approval + modes)

- **`macros.json` → `mode`:** `read` (default) or `editSuggestion`. Matches Rust `MacroMode` and the Menu dropdown.
- **User approval for writes:** `WriteApprovalGate` (see `src-tauri/src/automation.rs`). The user must mint a **one-shot token** via **`mint_automation_approval`** after an explicit **Approve next write action** click in the macro-result window (`editSuggestion` only). Any future scroll, click, clipboard, or find/replace step must call **`consume_automation_approval` { token, action }** before running (single use, ~120s TTL). **`revoke_automation_approval`** clears an unused token.
- **OCR / mouse policy (hook):** `click_allowed_in_overlay_rect` — reserved for validating that a click target lies inside the expanded OCR/highlight rectangle before SendInput.
- **Read path:** `AutomationActionKind::ReadCaptureOnly` does not require a token.

We should treat macros as one of a small set of **modes** (stored in `macros.json` or derived from template id):

| Mode | Model output | Overlay | Execute |
| ---- | ------------ | ------- | ------- |
| `highlight` / `qa` | Anchors + optional summary | Boxes (+ nametag only if `recommendation` present) | No |
| `summarize` | Summary (+ optional anchors for “where I looked”) | Optional light highlights | No |
| `editSuggestion` | Per-region: `find`, `replace`, `recommendation` (short) | Boxes + **nametag** above box | **Yes**, after confirmation |

**Rule:** Nametag + replace fields appear only when `mode === editSuggestion` (or equivalent flag), so plain summarize macros never imply Execute.

## 3. Long-document pipeline (autoscroll + multi-capture)

### 3.1 High-level flow

1. User triggers macro on **foreground window** (e.g. Google Doc).
2. **Segmentation controller** (new Rust module) runs:
   - Record `CaptureMeta` for the client rect (same physical rect story as today).
   - **Page / viewport loop:**  
     - Capture image N → save path + index.  
     - Issue **scroll** (see §3.2) by one “step” (viewport fraction or line delta).  
     - Stop when: max pages, duplicate frame (perceptual hash / size similarity), end-of-document heuristic, or user cancel.
3. **Model calls** (flexible):
   - **A. Batched images:** one request with multiple images + instruction “these are ordered vertical slices of the same document.”  
   - **B. Staged:** summarize pass on all slices, then a second pass with only slices that contain edit targets (cheaper, more control).
4. **Response** returns JSON that includes either:
   - Global summary + **targets on slice index** (which image) + anchor text or boxes, or  
   - Normalized **document coordinates** if we later keep a single scroll-space model (harder); v1 should stay **per-slice**.

### 3.2 Scrolling implementation (Windows)

Priority order (spike each behind a feature flag):

1. **SendInput wheel / Page Down** toward the focused window — simplest, works for many scrollable areas when focus is correct.  
2. **UI Automation** `ScrollPattern` where available — more precise for some controls, absent in many web views.  
3. **Browser-only path (future):** extension or CDP — out of core Scope until product needs it.

**Risks:** Google Docs uses a custom editor surface; wheel events usually work when the editor has focus, but **focus** and **scroll container** must be validated in a spike. Always show a **visible “Scope is scrolling”** state (roadmap Phase 3 already mentions this).

### 3.3 Deduplication and ordering

- Store `(slice_index, scroll_offset_estimate, image_path, CaptureMeta clone per slice or shared meta + crop offset)` in a session struct.  
- **Duplicate detection:** optional downscaled hash to avoid infinite loops if scroll does not move content.  
- **User cap:** `maxSlices` (e.g. 20) and `maxPayloadMb` before aborting with a clear message.

## 4. Model contract (v1 proposal)

Extend the existing minified JSON pattern. **Only fields relevant to the macro mode need to be populated.**

```json
{
  "summary": "…",
  "mode": "editSuggestion",
  "slices": [
    {
      "sliceIndex": 0,
      "anchors": [
        {
          "label": "Opening",
          "text": "visible substring for OCR",
          "recommendation": "Tighten this sentence; remove redundancy.",
          "find": "exact or marked span of text to replace",
          "replace": "proposed replacement text"
        }
      ],
      "boxes": []
    }
  ]
}
```

**Compatibility:** For single-capture macros, omit `slices` and keep today’s top-level `anchors` / `boxes`; the backend normalizes to `slices: [{ sliceIndex: 0, … }]`.

**Nametag source:** `recommendation` (short, ≤ ~120 chars enforced in guardrails). Shown only in `editSuggestion` mode (or when `recommendation` is non-empty and Execute is enabled for that macro).

**Find/replace semantics (v1):**

- `find` is **literal** first match within the OCR-bounded region (or within whole slice if region is the whole capture).  
- Optional v2: allow `findRegex` behind a danger flag.  
- If multiple matches: policy = “first in reading order” or “fail and show disambiguation in result panel”.

## 5. Overlay UI: nametag + Execute

### 5.1 Nametag

- Render **above** the existing box (already have label chip styling — extend with a second line or smaller font for `recommendation`).  
- Style distinct from pure `label`: e.g. muted background, italic or smaller type, icon “💡” optional.  
- **Summarize macros:** nametag omitted unless you intentionally add non-executable callouts later.

### 5.2 Result panel / chrome

- **editSuggestion:** show **Preview** diff (find → replace) per target and primary **Execute** (and **Cancel**).  
- **Safety:** Execute requires **explicit click** or chord (never default Enter). Optional “type CONFIRM” for destructive batches.  
- **Progress:** Applying N replacements shows a thin progress strip; failures list with slice + anchor label.

### 5.3 Shift+Enter and multi-step

- Today: Shift+Enter advances overlay **step** index or dismisses.  
- Future: tie **scroll-to-slice** + “next recommendation group” to the same choreography as autoscroll session state (already stubbed comment in Rust).

## 6. Execute: find/replace inside “the box”

This is the highest-risk subsystem; plan in tiers.

### Tier A — Clipboard + keyboard ( pragmatic, flaky )

1. OCR/mouse to focus region (center click once, user-approved).  
2. Select-all in region or triple-click paragraph — **app-dependent**.  
3. Clipboard read/write + paste — **destructive**, hard to localize to “only inside box.”

**Verdict:** fallback only with loud warnings.

### Tier B — Simulated typing (moderate )

1. Click inside box bounding rect (converted to screen coords; already aligned with overlay).  
2. Open Find (Ctrl+H / Ctrl+F — **varies**) — fragile.  
3. Type find string, replace, confirm.

**Verdict:** possible for narrow “supported apps” list; automate behind “Experimental.”

### Tier C — Accessibility / IA2 (preferred where it works )

- Some hosts expose editable text ranges with bounds; could map OCR box to accessibility range and invoke **ValuePattern** setValue or text patterns.  
- **Google Docs:** historically limited via standard UIA; expect **Tier B + focused spikes** unless using extension.

### Tier D — In-browser / editor integrations (later)

- Chrome extension with `selection`/`Range` for Google Docs → precise replace with user consent.

**Recommendation for v1 execute:** Ship **Tier B** gated behind experimental flag for **Notepad / plain Win32 edits** first; parallel spike **Tier D stub** design for Chromium. Docs: advertise Google Docs Execute as **“preview + copy replace”** until extension lands.

## 7. Backend / Rust modules (sketch)

| Module | Responsibility |
| ------ | -------------- |
| `scroll/session.rs` | Loop: capture → scroll → stop conditions; emits `CaptureSlice` vec. |
| `macro_modes.rs` | Enum `MacroMode`; validation; which system guard variant to attach. |
| `vision_response.rs` | Parse extended JSON → normalized internal `VisionPlan` with slices + anchors. |
| `text_locate.rs` (existing) | OCR anchors per slice image. |
| `execute/find_replace.rs` | Given screen rect + find/replace strings, orchestrate Tier B/C attempts. |
| State | `Arc<Mutex<ActiveMacroSession>>` holding slices, pending replacements, undo notes. |

## 8. Prompt / guardrail split (stay consistent with Scope)

- **System guards** (per mode): output schema, slice indices, recommendation length, when `find`/`replace` are required, cardinality rules.  
- **User macro text** stays a **plain Task** description only.

Add **`editSuggestion`-specific system guard:** “Every anchor with a find/replace must include a one-line recommendation; find text must match visible text in the attached slice.”

## 9. Privacy and safety (execute-specific)

- Pre-Execute summary: “Scope will send keystrokes / clipboard to the focused application.”  
- **Blocklist** by process name or window title for Execute (already aligned with roadmap Phase 3).  
- **Undo:** Prefer apps with Ctrl+Z; document that Scope cannot guarantee transactional rollback across rich editors.

## 10. Phased delivery (suggested)

| Milestone | Deliverable |
| --------- | ----------- |
| **M1** | Scroll session + N captures + single multi-image request + summary in result panel (no new overlay fields). |
| **M2** | `slices[]` in JSON; map highlights to correct slice overlay; Shift+Enter cycles slice-scoped highlights. |
| **M3** | `editSuggestion` mode + nametag rendering + Execute UI (preview only, copy-to-clipboard apply). |
| **M4** | Actual find/replace automation behind experimental flag + app allowlist; extension spike for Docs. |

## 11. Open questions

1. **Google Docs** — confirm scroll + focus behavior with SendInput-only approach on target hardware DPI.  
2. **Gemini multi-image limits** — max images per request vs batched summarize.  
3. **Undo UX** — store “before” snapshot per slice image for audit log only vs true transactional replace.  
4. **Concurrency** — block other Scope macros while Execute session active?  
5. ~~**Macro schema** — add `mode: "editSuggestion"` to `macros.json`~~ **Done** — `mode` on each `MacroDef`.

---

*Maintain this doc when milestones close or when Execute tier strategy changes.*
