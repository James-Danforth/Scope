# Privacy and security

Screen capture is **highly sensitive**. This document lists expectations you should design for **before** shipping binaries to others.

## Threat model (simplified)

| Risk | Mitigation direction |
| --- | --- |
| Accidental capture of secrets | Default to **active window** or user-drawn region; show preview before send |
| Data exfiltration | TLS only; pin provider endpoints where practical; no third-party SDKs without review |
| Local malware | Normal OS hardening; signed builds; least privilege (avoid admin) |
| Prompt injection from on-screen content | User education; optional “strip formatting / OCR only” modes for high-risk contexts |

## Principles

1. **No surprise transmission** — Every network request tied to a capture must map to a deliberate user action (or clearly labeled automation they enabled).
2. **Preview or summary** — Show what will be sent: thumbnail, dimensions, and destination provider name.
3. **Retention** — Do not retain images on disk longer than needed for the request; document any cache and offer “clear local data.”
4. **Logging** — Crash logs must not include screenshots or API keys.

## Compliance and user messaging

- Write a short **Privacy Policy** that states: what is captured, what is sent, what is stored, retention, subprocessors (model providers), and user controls.
- On first run and when capture policy changes, use **plain language** consent for screen recording permissions (macOS) and network access.

## Provider API usage

- Store API keys in OS credential stores (Keychain, Credential Manager, Secret Service), not plain text in config files when avoidable.
- Scope requests to minimum fields required by the API.
- Understand provider **data usage** terms (training opt-out, enterprise BAAs if targeting healthcare, etc.).

## Organizational use

If Scope ever targets companies:

- Admin-configurable **allowlist / denylist** of apps or URLs.
- Optional **no cloud** mode with local inference.
- Audit trail of “request sent” without storing image bytes.

## Checklist before beta

- [ ] User can cancel between capture and send.
- [ ] Visual indicator when Scope is listening or capturing (no silent capture).
- [ ] Documented keyboard shortcut to **panic-disable** Scope (unregister hotkeys, hide overlay).
- [ ] Security contact or process for vulnerability reports.

Update this checklist as the implementation solidifies.
