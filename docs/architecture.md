# Architecture (high level)

This document describes a **plausible** system shape for Scope. Final choices depend on target OS, performance, and store policies.

## Platform strategy

- **Ship first on Windows 10/11** — Validate overlay UX, hotkeys, and capture where you are building today.
- **Target all major desktop OSes later** — macOS and Linux should be first-class eventually, but **do not block v0 on parity**. Implement features behind a small **platform interface** (capture, global shortcuts, “work area” geometry for bottom-right anchoring, credentials) so Windows can ship while other backends catch up.
- **Recommended shell (Windows now, cross-platform later)** — **Tauri 2** or **Electron**, with the **circle + expanding toolbar** built as a transparent, frameless web view. Both run the same UI on Windows, macOS, and Linux; you swap or extend **native modules** only where the web stack is weak (fine-grained click-through regions, some capture paths).
- **Avoid “Windows-only UI stack” (for example WinUI-only)** if the goal is one product across platforms—unless you accept rewriting the shell later or maintaining parallel clients.

macOS will need clear **Screen Recording** permission UX; Linux will need **Wayland vs X11** decisions for global shortcuts and capture. Plan copy and fallbacks when you add those targets.

**Current scaffold:** Tauri 2 + React + Vite at the repo root (`src/`, `src-tauri/`): transparent, always-on-top main window; Rust positions it using the primary monitor **work area**; the window keeps a **fixed size** so the **orb** does not shift while the menu animates in place above it (empty chrome uses `pointer-events: none` when collapsed so clicks pass through except on the orb).

## Logical components

```mermaid
flowchart LR
  subgraph client [Scope client]
    UI[Toolbar and overlay]
    HK[Hotkey manager]
    CAP[Capture service]
    POL[Policy and redaction]
    RTR[Prompt router]
    UI --> HK
    HK --> CAP
    CAP --> POL
    POL --> RTR
  end
  subgraph remote [Remote]
    API[Model provider API]
  end
  RTR --> API
```

1. **Toolbar / overlay** — Small always-on-top UI (for example bottom-right), settings entry point, and visual feedback when capture runs.
2. **Hotkey manager** — Registers global or scoped shortcuts; debounces; shows conflicts with OS and other apps.
3. **Capture service** — Takes screenshots of a region, window, or display; produces encoded images and optional OCR text later.
4. **Policy and redaction** — Enforces “what may be sent”; future hooks for blur regions, blocklist windows, or “text only” modes.
5. **Prompt router** — Maps intents (for example `email`) to system + user messages, attaches images, calls the provider, streams results back to a minimal results UI.

## Data flow (one request)

1. User presses chord (for example `Fn` + `S` + intent).
2. Client validates chord, shows transient “capturing…” state.
3. Capture service grabs pixels per policy (window bounds vs full screen).
4. Router builds the request: model id, messages, image attachments, user/org metadata if applicable.
5. TLS to provider API; stream tokens to UI.
6. Client logs **minimal** telemetry locally or remotely per privacy policy; never log raw images by default.

## Platform and implementation options

| Approach | Pros | Cons |
| --- | --- | --- |
| **Tauri** (Rust + web UI) | Smaller binaries, modern web stack for UI | Native capture and global shortcuts need careful platform code |
| **Electron** | Mature ecosystem, rapid UI iteration | Larger footprint, same native concerns |
| **Native** (Swift, C#, etc.) | Best OS integration | Best for a **single** OS; multiple codebases (or heavy conditional compilation) for “all platforms” |

Prefer **Tauri or Electron** for Scope’s cross-platform goal; reserve **native** only for small plugins or a future rewrite if the hybrid approach hits a wall.

## Integrations

- **Phase 1** — Direct HTTPS to a partner or bring-your-own-key OpenAI-compatible endpoint.
- **Phase 2** — OAuth and managed billing through a partner dashboard.
- **Optional** — Plugin hooks for “send text only” or “attach file from disk” without capture.

## Key engineering risks

- **Global shortcuts** — Conflicts with games, VMs, and accessibility tools; offer rebinding and diagnostics.
- **Multi-monitor and DPI** — Coordinate systems and scaling bugs are common in capture code.
- **Latency** — Large full-screen PNGs; consider JPEG quality, downscale, or region-first capture.
- **Security** — Malware could abuse screen capture APIs; follow store guidelines and code signing; never run elevated without a clear reason.

## Repository layout (future)

When code exists, a typical layout might be:

- `apps/desktop` — Shell application
- `packages/capture` — OS-specific capture
- `packages/ai` — Provider clients and streaming
- `docs` — Product and engineering docs (this folder)

Adjust names to match the stack you choose.
