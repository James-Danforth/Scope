# Vision

## Problem

Knowledge workers already split attention between their primary tools and separate AI surfaces. Copy-pasting into a browser tab breaks flow; many in-app assistants only understand one domain. People want **fast, contextual help** tied to **what they are looking at right now**, without abandoning the window they care about.

## Solution

Scope is a **desktop-first** layer that:

1. Stays visually lightweight (toolbar / affordance you learn once).
2. Reacts to **explicit** shortcuts you choose.
3. Sends **only what you triggered**—typically a screen snapshot plus prompt metadata—to an AI backend you configure or that a partner provides.

The mental model: **“I invoke Scope; Scope sees what I allow for this request.”** It is not ambient surveillance by default.

## Primary users

- **Individual professionals** — Email, slides, spreadsheets, ticketing, internal tools.
- **Developers** (secondary) — They already have rich in-editor AI; Scope still helps for browser-only flows, design tools, or apps without assistants.

## Representative scenarios

| Scenario | User intent | Scope behavior (conceptual) |
| --- | --- | --- |
| Email polish | Improve tone and clarity | Chord + “email” template: capture compose pane or window, suggest edits |
| Slide review | Catch inconsistencies or weak bullets | Capture slide area, optional speaker notes |
| Support ticket | Draft reply from case details | Capture ticket view, respect paste policies |
| Reading dense UI | “What does this setting do?” | Capture settings panel, short Q&A |

## Design principles

1. **Explicit over ambient** — No hidden always-on screen streaming without clear UI, consent, and controls.
2. **Local trust boundary** — Users should understand what leaves the device on each action.
3. **App agnostic** — Prefer OS-level hooks and capture over deep integrations per app (integrations can come later).
4. **Keyboard-first** — Power users drive Scope from the keyboard; pointer interactions supplement, not replace.

## Non-goals (initially)

- Replacing full IDE AI (Cursor, Copilot in VS Code).
- Fully automated agents that drive the mouse across arbitrary apps without confirmation (high risk, high complexity).
- Being the system of record for secrets (passwords, keys should never be encouraged in prompts tied to full-screen dumps without redaction).

## Business direction (working hypothesis)

Partner with one or more model providers so Scope can ship **official APIs**, predictable pricing, and compliance-friendly data handling—similar to how editors bundle AI with clear provider relationships. The product differentiator is **workflow and capture UX**, not owning the foundation model.

## Open product questions

Document decisions here as you resolve them:

- **Per-window vs per-display** anchoring for the toolbar.
- **Global hotkeys vs app-specific** behavior when the OS reserves keys.
- **Freeform prompts vs templates** (“email”, “summarize”) for discoverability.
- **Offline / local models** vs cloud-only for v1.
