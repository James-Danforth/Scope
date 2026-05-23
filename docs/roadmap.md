# Roadmap

Phases are **suggestions**, not commitments. Reorder based on what validates the product fastest.

## Phase 0 — Discovery (docs only)

- [x] Vision and positioning documented.
- [x] First OS: **Windows 10/11**; macOS / Linux deferred until core loop works (see `docs/architecture.md` — platform strategy).
- [x] Spike: global hotkey + full-screen capture to file (wired through macro + Gemini in app).
- [ ] Legal: review screen capture and API terms for chosen provider.

## Phase 1 — Prototype (“see and ask”)

**Goal:** Prove the core loop in under a day of AI wiring.

- Floating toolbar or tray icon with “Capture and ask” flow.
- One provider, one model, bring-your-own API key acceptable.
- Simple prompt box after capture; stream response in a small window.
- Local-only logging; no cloud analytics.

**Exit criteria:** You personally use it once per day for real tasks without frustration.

## Phase 2 — Macros and intents

**Goal:** Your `Fn + S + email` style workflow.

- Configurable chords and named templates (system prompt + user slot).
- Clear overlay “guide” mode: draw boxes / highlights over relevant UI regions (no clicks yet).
- Optional “commentary” overlay: show callouts near highlighted text (e.g., email tone suggestions).
- Optional region picker before capture.
- Basic settings: model, temperature, capture target (active window vs display).
- **Planning doc:** `docs/macro-automation-plan.md` — long-doc autoscroll + multi-capture, edit-suggestion nametags, and Execute (find/replace) milestones.
- **Planning doc:** `docs/prompts-and-image-tokens.md` — system prompt layers (mode + user Task), image preprocessing for vision cost, and pre-send preview.

**Exit criteria:** Non-author user can set up a chord without reading source code.

## Phase 3 — Trust and polish

**Goal:** Safe enough for a wider beta.

- Clear pre-send summary: “This image will be sent to {provider}.”
- Redaction or crop tools; blocklist by app title or executable (platform-dependent).
- Assisted navigation (opt-in): autoscroll + step-by-step click suggestions (user confirms each action).
- Page reading helpers: scroll/click to collect context for summaries (e.g., email threads) with a visible “recording” indicator (detailed sequencing in `docs/macro-automation-plan.md`).
- Crash reporting with PII scrubbing; opt-in telemetry.

**Exit criteria:** Privacy-and-security checklist in `docs/privacy-and-security.md` is largely implementable from the UI.

## Phase 4 — Partner-ready v1

**Goal:** Revenue or distribution through a provider relationship.

- OAuth or API keys managed by Scope (not only BYOK).
- Usage metering, rate limits, and upgrade messaging.
- MSI / signed installer or store listing.
- Partner co-marketing materials aligned with their API branding rules.

## Parking lot

- **macOS and Linux** parity: same shell (Tauri/Electron), separate backends for capture, global shortcuts, tray, and permissions; on Linux, plan **Wayland vs X11** for shortcuts and capture.
- On-device models for offline mode.
- Team / org admin: policy templates, audit logs.
- Browser extension for “capture this tab only” (different trust model).
