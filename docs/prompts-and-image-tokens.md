# Design: system prompts and image token economics

This document plans how Scope should **spend model context wisely** and **make macros reliably useful**. It complements `docs/vision.md`, `docs/architecture.md`, `docs/privacy-and-security.md`, and `docs/macro-automation-plan.md`.

**Status:** Partially implemented — see §11. Image crop/blur and pre-send preview are still design-only.

---

## 1. Problem statement

Scope’s product value is not “send a screenshot to a chatbot.” It is **grounded assistance on whatever the user is already doing** — highlights, summaries, and (for edit macros) precise find/replace suggestions the app can execute.

Today that loop depends on two expensive inputs:

1. **Vision tokens** — full-window PNGs (often multiple slices) attached to every macro run.
2. **System instructions** — a single large guard string in `macro_prompt.rs` plus a thin user turn (`Macro`, `Hotkey`, `Task`).

When either is misaligned, users pay in **latency, API cost, and failed OCR/execute paths** — not in abstract “token counts.”

**Hypothesis:** The highest leverage improvements are (a) **stronger, mode-specific system prompts** tied to measurable outcomes, and (b) **deliberate image preprocessing** so the model sees signal, not chrome.

---

## 2. Current state (as implemented)

### 2.1 Request shape

| Layer | Source | Notes |
| ----- | ------ | ----- |
| System | `build_system_guard()` in `src-tauri/src/macro_prompt.rs` | `SYSTEM_GUARD_READ` + optional `EDIT` + optional `MULTISLICE` blocks concatenated |
| User text | `user_lines()` | `Macro`, `Hotkey`, optional `Screenshot:WxH`, slice count, `Task:` = macro `description` |
| Images | Last user turn, Gemini only | Raw PNG bytes base64-inlined; all slices on one request (`ai/mod.rs`, `gemini.rs`) |

Macro modes (`MacroMode` in `automation.rs`):

- **`read`** — anchors + summary for overlay/OCR.
- **`editSuggestion`** — adds `find` / `replace` / `recommendation`; execution is user-gated.

Scroll capture (`scroll_capture` + `MacroDef.scroll_capture`) can attach up to `SCOPE_SCROLL_MAX_SLICES` (default 80, clamped 200) PNGs per run.

### 2.2 What we do *not* do today

- No resize, re-encode, crop-to-content, or chrome stripping before API send.
- No per-macro system prompt overrides (only global guards + user `Task`).
- No staged model calls (cheap text pass → expensive vision pass).
- No token/cost estimation in UI.
- `architecture.md` lists **Policy and redaction** as a component — not wired for images yet.

### 2.3 Known failure modes (prompt + pixels)

| Symptom | Likely cause |
| ------- | ------------- |
| OCR misses anchor | `text` not literal on screen; wrong `sliceIndex`; slice captured mid-scroll |
| Edit applies to wrong place | Wrong slice; chrome mistaken for document; `find` not character-exact |
| Model returns prose or markdown | Guard says JSON-only but is long; model drifts on complex Tasks |
| High cost / slow response | Many full-resolution slices + long system string |
| Useless summary | Task vague; system doesn’t define “good” for that macro intent |

---

## 3. Goals and non-goals

### Goals

1. **Useful by default** — A new macro author writes a short Task; Scope’s system layer supplies role, output contract, and negative examples so replies are actionable.
2. **Predictable cost** — Upper bounds on vision payload per run; user-visible estimate before send when possible.
3. **Preserve execute safety** — Image transforms must not remove text the model needs for literal `find` strings; OCR still runs on **full-resolution local PNGs** for overlay/execute even if the model sees a reduced copy.
4. **Mode-aware behavior** — Read vs edit vs (future) summarize-only macros get different system DNA, not one mega-prompt.

### Non-goals (this design pass)

- Training or fine-tuning custom models.
- Replacing OCR with model-proposed pixel boxes as the default (anchors stay primary).
- Automatic apply without user approval (unchanged).

---

## 4. System prompt strategy

### 4.1 Design principle: layered prompts

Split instructions into **stable layers** the code assembles at runtime. Avoid one 3k-token monolith that every macro inherits in full.

```
┌─────────────────────────────────────────┐
│ L0 — Platform identity (short, stable)  │  Who Scope is; JSON-only; no secrets
├─────────────────────────────────────────┤
│ L1 — Mode contract (read | edit)        │  `MacroMode` — output schema + execute rules
├─────────────────────────────────────────┤
│ L2 — Capture context (conditional)      │  Single vs multi-slice; WxH; slice order
├─────────────────────────────────────────┤
│ L3 — User Task (author-written)         │  `macro.description` — the macro's intent
└─────────────────────────────────────────┘
```

**L0–L2** live in Rust (versioned, reviewed). **L3 is whatever the user wrote** when they configured the macro — not a separate template catalog. Product types are only **`read`** vs **`editSuggestion`** (`MacroMode`); that is the right level of built-in “intent typing.”

**Rejected (for now):** Hardcoded per-domain templates (`email.polish`, etc.) — duplicates what users already express in `description`. **Also rejected:** a one-time Gemini call at macro save to “compile” an intent template — extra cost, non-determinism, and little gain over a clear user Task plus strong L0–L2 guards.

### 4.2 Strengthening what matters

The current guard (`SYSTEM_GUARD_READ` et al.) is strong on **JSON shape and OCR anchor rules** but weak on **task quality** and **reasoning strategy**. Proposed additions by mode:

#### Read macros

- **Task interpretation:** Restate the user’s goal in one sentence before selecting anchors (internal chain-of-thought is fine if the API supports it; otherwise bake into `summary`).
- **Negative space:** Explicitly ignore notifications, ads, IDE sidebars unless the Task names them.
- **Evidence rule:** Every anchor must support the `summary`; if the Task asks “what’s wrong with X,” anchor X.
- **UI authoring help** (not system text): short examples in the macro editor (“be specific about count, tone, what to ignore”) so users write better Tasks — not injected into every request.

#### Edit macros

- Keep strict **literal `find`** rules (already present); add:
  - **Pre-flight checklist** in system text: (1) locate document body, (2) verify substring visible, (3) draft `replace` that continues the sentence, (4) assign `sliceIndex`.
  - **Ambiguity policy:** If the same substring appears twice, prefer the instance that matches Task focus; if still ambiguous, omit anchor and explain in `summary`.
  - **Batch limits:** Default max N edit anchors per run (e.g. 5) unless Task requests more — reduces execute risk and token churn.

#### Multi-slice

- Keep slice-index rules; add **dedup guidance:** “If the same heading appears in adjacent slices due to overlap, attach only the slice where it is fully readable.”
- Tell the model **overlap is expected** between consecutive slices so it does not re-highlight the same paragraph on slice N and N+1.

### 4.3 User turn shape

Keep the user message machine-readable:

```
Macro: Polish email
Hotkey: ctrl+shift+m
Capture: 1920×1080px (model may be downscaled; OCR uses full res)
Task:
Improve tone for the visible draft. Ignore inbox list and ads.
```

Avoid duplicating system rules in `Task`. Authors should describe **what**, not **how to format JSON**.

### 4.4 Provider-specific notes

| Provider | System handling | Action |
| -------- | ---------------- | ------ |
| Gemini | `systemInstruction` + inline PNG on user turn | Primary target; tune for Flash vs Pro |
| Anthropic / OpenAI-compat | No images in macro flow today | If enabled later, align schema; consider separate vision model |

### 4.5 Evaluation (how we know prompts improved)

Maintain a **golden set** of anonymized captures + Tasks + expected JSON properties:

| Check | Automated? |
| ----- | ------------ |
| Valid JSON, no markdown fence | Yes |
| Anchor count within Task bounds | Yes |
| Every `text` substring found by OCR on correct slice | Yes |
| Edit: `find` matches `text` or documented exception | Yes |
| Human: summary helpful | Manual rubric (1–5) |

Run golden set on prompt changes in CI (mock OCR or recorded box positions). Track regression rate and median tokens/request.

---

## 5. Image token economics

Vision models charge roughly by **image tiles / resolution**, not file size on disk. Scope currently sends **unmodified PNGs** at native client rect resolution, × slice count.

### 5.1 Where tokens go today

```
Foreground HWND client rect
        → RGBA capture (full DPI)
        → PNG on disk (lossless)
        → base64 inline (same pixels) × N slices
        → single Gemini generateContent
```

For a 1920×1200 window, 10 slices ≈ ten full-frame vision encodes in one request — often the dominant cost.

### 5.2 Design rule: dual pipeline

| Pipeline | Resolution | Purpose |
| -------- | ------------ | ------- |
| **Model image** | Reduced, optionally cropped | Reasoning, anchor selection, summary |
| **OCR / execute image** | Full-res capture on disk | `text_locate`, find/replace, overlay boxes |

The UI and automation paths must **never** use the model-downscaled bitmap for OCR unless we prove equivalence (unlikely).

### 5.3 Optimization techniques (prioritized)

#### P0 — Quick wins (low risk)

| Technique | Description | Token impact | Risk |
| --------- | ----------- | -------------- | ---- |
| **Max dimension cap** | Long edge ≤ 1280 or 1536 before encode; preserve aspect | High | Small text harder to read; mitigated by full-res OCR |
| **JPEG/WebP for model** | Quality 80–85 for API; keep PNG locally | Medium–high | Artifacts near small text; tune quality |
| **Slice budget** | Default lower `max_slices`; stop on duplicate frame (already partially planned) | High | May miss very long docs |
| **Single-slice when possible** | Heuristic: if content height ≤ viewport, disable scroll | High | None |

#### P1 — Cropping and chrome removal

| Technique | Description | Token impact | Risk |
| --------- | ----------- | -------------- | ---- |
| **Document crop** | Detect largest “content” rectangle (margin trim, exclude obvious title bar within client area) | High | May crop needed UI if Task targets chrome |
| **Per-app profiles** | Optional insets for known apps (Docs, Outlook, VS Code) | Medium | Maintenance |
| **User region** | Pre-macro marquee selection (roadmap) | Very high | UX friction |

**Cropping policy:** Only auto-crop when macro template sets `capturePolicy: document` or user enabled “trim chrome.” Otherwise send full client rect.

#### P1 — Blur and redaction (privacy + tokens)

| Technique | Description | Token impact | Risk |
| --------- | ----------- | -------------- | ---- |
| **Blur regions** | User-defined or heuristic (avatar stacks, email addresses in sidebar) | Medium | Must not blur text needed for `find` |
| **Sidebar zero-out** | Solid fill vs blur for non-document panels | Medium | Model may hallucinate content in filled areas — instruct “ignore solid gray regions” |

Blur applies to **model image only**; full-res retained locally. Show **preview** in pre-send UI (`privacy-and-security.md`).

#### P2 — Smarter capture strategy

| Technique | Description |
| --------- | ----------- |
| **Staged calls** | Pass 1: downscaled thumbs + “which slices matter?” Pass 2: full detail on 1–3 slices only |
| **Text-first** | Where accessible, attach OCR/plain text from capture + one image for layout |
| **Overlap reduction** | Scroll ~90% viewport height per slice to reduce duplicate content across images |
| **Perceptual dedup** | Skip slice if mean diff &lt; threshold (extend existing end-of-scroll heuristic) |

#### P3 — Future

- On-device layout model to segment document vs chrome.
- Vector “scroll map” instead of N images for summarize-only macros.

### 5.4 Configuration surface

Add macro-level and global settings (names illustrative):

| Setting | Scope | Default |
| ------- | ----- | ------- |
| `modelImageMaxEdgePx` | global | 1280 |
| `modelImageFormat` | global | `jpeg` |
| `modelImageQuality` | global | 85 |
| `capturePolicy` | macro | `fullWindow` \| `documentCrop` \| `userRegion` |
| `scrollCapture.maxSlices` | macro / env | 20 (lower than today’s 80) |
| `scrollCapture.sliceOverlap` | macro | 0.1 viewport |
| `redaction.enabled` | macro | false |

Env vars (`SCOPE_*`) remain for dev tuning; ship sane product defaults in settings UI.

### 5.5 Pre-send UX (trust + cost)

Before `generateContent`:

1. Thumbnail strip of **what the model will see** (after processing).
2. Line items: `N images · ~estimated tokens · provider · model`.
3. Toggle: “Also send full resolution” (off by default for read; **on** for edit if we detect quality risk).
4. Link to privacy summary.

Estimation can start as a lookup table by resolution + slice count; refine with provider usage metadata when available.

---

## 6. Proposed architecture

```mermaid
flowchart TB
  CAP[Capture service\nfull-res PNG + CaptureMeta]
  POL[Image policy pipeline\nresize / crop / blur / encode]
  PR[Prompt composer\nL0–L4 layers]
  OCR[OCR and overlay\nalways full-res paths]
  API[Gemini generateContent]
  CAP --> POL
  CAP --> OCR
  POL --> PR
  PR --> API
  API --> OCR
```

New module (conceptual): `src-tauri/src/image_policy.rs`

- `prepare_model_images(paths, policy) -> Vec<ModelImage>`
- `estimate_vision_cost(images, model) -> Estimate`

`macro_prompt.rs` becomes `prompt_composer.rs` + `prompts/` data directory.

---

## 7. Phased delivery

### Phase A — Prompt quality (1–2 weeks)

- [x] Refactor guards into L0–L2 layers (`macro_pipeline/prompts.rs`).
- [ ] Golden JSON tests (no network) + manual rubric doc.
- [ ] Authoring guide in macro UI: “Write Tasks like…”

**Exit:** Golden set pass rate ↑; fewer markdown-wrapped replies.

### Phase B — Image quick wins (1 week)

- [x] Model pipeline: max edge + JPEG encode; keep PNG for OCR.
- [ ] Lower default `max_slices`; document env overrides.
- [ ] Log per-run: slice count, bytes sent, dimensions (no image bytes in logs).

**Exit:** Median request payload ↓ ≥40% on typical 3-slice run (measure before/after).

### Phase C — Policy + preview (2 weeks)

- [ ] `capturePolicy` + document crop heuristic (Windows spike).
- [ ] Pre-send preview with estimates.
- [ ] Optional blur/sidebar redaction for model image.

**Exit:** User can see and cancel before send; privacy checklist item satisfied.

### Phase D — Advanced (later)

- [ ] Staged slice selection.
- [ ] Per-app crop profiles.
- [ ] Prompt A/B via feature flag.

---

## 8. Open questions

1. **Gemini tile math** — Confirm pricing/tile rules for `gemini-2.5-flash` vs Pro; caps may differ.
2. **Edit macros and downscaling** — Is 1280px edge enough for reliable literal `find`, or do we require full-res for edit mode only?
3. **Multi-provider** — Invest in vision for Anthropic/OpenAI or stay Gemini-first for macros?
4. **Overlap default** — Trade scroll capture speed vs duplicate anchors across slices.

---

## 9. Success metrics

| Metric | Target (90 days post Phase B) |
| ------ | ------------------------------ |
| OCR anchor hit rate | ≥85% on golden set |
| JSON parse failure rate | &lt;2% |
| Median vision bytes per macro run | −40% vs baseline |
| User-cancel at preview | Track; aim &lt;10% after tuning |
| “Useful” manual score (internal dogfood) | ≥4/5 |

---

## 11. Implemented pipeline (`macro_pipeline`)

The Rust module `src-tauri/src/macro_pipeline/` runs a **deterministic** path on every macro hotkey:

| Stage | Module | What it does |
| ----- | ------ | ------------- |
| **Preprocess macro** | `preprocess_macro.rs` | Trim fields, normalize Task whitespace — **does not rewrite** user intent |
| **Preprocess images** | `preprocess_images.rs` | Full-res PNGs kept for OCR; model gets JPEG downscale (`SCOPE_MODEL_IMAGE_MAX_EDGE`, default 1280; `0` = send PNG) |
| **Prompts** | `prompts.rs` | L0–L2 system (platform + `MacroMode` + slice count) + user Task |
| **API** | `ai/` | Gemini only for vision; mime from file extension |
| **Postprocess** | `postprocess.rs` | Strip markdown fences, parse JSON, clamp `sliceIndex`, dedupe anchors, cap count, build reply text |

Orchestration: `PreparedPipeline::prepare` → `ai_chat_params` → `postprocess_model_response`. Temp files under `captures/model-prepared/` are deleted on drop.

Env knobs: `SCOPE_MODEL_IMAGE_MAX_EDGE`, `SCOPE_MODEL_JPEG_QUALITY`.

---

## 10. References in repo

| Area | Location |
| ---- | -------- |
| Macro pipeline | `src-tauri/src/macro_pipeline/` |
| Macro schema | `MacroDef` in `src-tauri/src/lib.rs` |
| Gemini attach | `src-tauri/src/ai/gemini.rs` |
| Scroll capture | `src-tauri/src/scroll_capture.rs` |
| Automation modes | `src-tauri/src/automation.rs` |
| Long-doc plan | `docs/macro-automation-plan.md` |
| Privacy expectations | `docs/privacy-and-security.md` |

---

## Appendix A — Example model image policy

```text
capturePolicy: documentCrop
modelImageMaxEdgePx: 1280
modelImageFormat: jpeg
modelImageQuality: 85
scrollCapture.maxSlices: 12
```

OCR and overlay continue to read `captures/capture-active-*.png` at native resolution.
