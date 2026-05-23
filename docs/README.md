# Scope documentation

Welcome to the documentation for **Scope**, a desktop AI companion that uses optional screen context and keyboard-driven workflows so you do not have to leave the app you are in.

## Read order

1. **[vision.md](vision.md)** — What Scope is for, who it is for, and representative workflows.
2. **[privacy-and-security.md](privacy-and-security.md)** — How sensitive capture is; what you must design for before shipping.
3. **[architecture.md](architecture.md)** — Components, data flow, and technology choices to decide.
4. **[roadmap.md](roadmap.md)** — Suggested phases from prototype to a partner-ready v1.
5. **[prompts-and-image-tokens.md](prompts-and-image-tokens.md)** — System prompt layering (read/edit modes + user Task), image token optimization (crop, blur, dual pipeline).

## Audience

- **Founders / PMs** — Vision and roadmap.
- **Engineers** — Architecture and privacy; implementation notes will grow here as the repo gains code.
- **Partners** — Vision plus privacy-and-security for API and compliance conversations.

## Conventions

- **“Capture”** means an explicit user action that records pixels (and optionally metadata) for a defined scope, not passive monitoring unless explicitly designed and disclosed.
- **“Chord”** means a key sequence that triggers Scope (for example modifier + prefix + intent).

## Adding new docs

Prefer small, focused files over one giant document. Cross-link from this index when you add a new page.
