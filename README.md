# Scope

**Scope** is a desktop companion that brings AI into whatever you are already doing—without opening a separate chat window. You stay in your email, IDE, browser, or document; Scope sees the same screen you see (when you ask it to) and runs prompts against that context.

## The idea in one sentence

One lightweight overlay and a small toolbar you always know where to find: press a chord, describe what you want (for example “email”), and get AI feedback grounded in what is on your screen.

## Why it exists

Most “AI in the workflow” products either live inside a single app (editor, browser) or force you to context-switch to a chatbot. Scope is **app-agnostic**: it attaches to *your* focus and *your* display, so the model can reason about the UI and content in front of you.

## Product sketch

- **Floating toolbar** — A small, persistent control (for example a circle anchored bottom-right) that signals Scope is ready and exposes quick actions.
- **Keyboard macros** — Composable chords (for example `Fn` + `S` + intent such as “email”) trigger capture + a scoped prompt template.
- **Screen-grounded requests** — The app captures the relevant region or full screen (policy-defined), optionally redacts sensitive areas in later versions, and sends image and/or text to the model.
- **Partnership model (long term)** — Similar to Cursor or VS Code: integrate official provider APIs, billing, and model routing rather than shipping a single opaque backend.

## Documentation

| Doc | Purpose |
| --- | --- |
| [docs/README.md](docs/README.md) | Index of all documentation |
| [docs/vision.md](docs/vision.md) | Problem, users, scenarios, non-goals |
| [docs/architecture.md](docs/architecture.md) | High-level system design and open choices |
| [docs/roadmap.md](docs/roadmap.md) | Phased delivery from spike to v1 |
| [docs/privacy-and-security.md](docs/privacy-and-security.md) | Screen capture, data flow, trust |

Start with **vision**, then **architecture**, then **roadmap** if you are building; read **privacy-and-security** before any capture or network code.

**Note:** Running `create-tauri-app` (or similar) with `--force` in this folder can overwrite files. Commit or back up `docs/` before re-scaffolding.

## Repository status

The repo includes **product documentation** under `docs/` and a **Tauri 2 + React** desktop shell (`src/`, `src-tauri/`) for Windows first.

## Development (Windows)

Prerequisites: [Rust](https://www.rust-lang.org/tools/install), Node.js, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for Windows.

```powershell
cd Scope
npm install
npm run tauri dev
```

You should see a small **always-on-top** window: a **circle** in the corner; click it to **expand the toolbar** upward. The window uses a **fixed height** so the orb stays in the same place; empty areas use **pointer-events: none** when collapsed so clicks pass through to apps behind (except the orb).

Build a release installer:

```powershell
npm run tauri build
```

## Tech stack

- **Tauri 2** (Rust) — windowing, positioning, native integration path.
- **React + TypeScript + Vite** — overlay UI (transparent window).

## Contributing

When code lands here, contribution guidelines can describe issues, branches, and review expectations. For now, iterate on docs via pull requests so vision and privacy assumptions stay explicit.

## License

To be determined.
