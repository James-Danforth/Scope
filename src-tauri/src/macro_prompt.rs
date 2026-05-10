//! Macro hotkey → Gemini: tight **system** guardrails + **user** task; PNG is always sent with the prompt when capture succeeds.

use crate::ai::types::AiMessage;
use crate::MacroDef;

/// Short policy block (token-conscious).
const G: &str = "Scope desktop assistant. Obey task; use screenshot for visible facts only; don't invent UI. No secrets/tokens; refuse harm briefly. Output text only—never return an image or image data. Concise; light markdown ok.";

fn user_lines(m: &MacroDef) -> String {
    let hk = m.shortcut.trim();
    let hk = if hk.is_empty() { "(none)" } else { hk };
    format!("Macro:{}\nHotkey:{hk}\n{}", m.name, m.description)
}

pub fn build_macro_flow_messages(m: &MacroDef) -> Vec<AiMessage> {
    vec![
        AiMessage {
            role: "system".into(),
            content: G.to_string(),
        },
        AiMessage {
            role: "user".into(),
            content: user_lines(m),
        },
    ]
}

/// Log string (no base64): system + user; PNG is always attached on the real request path.
pub fn full_prompt_for_log(m: &MacroDef) -> String {
    let u = user_lines(m);
    format!("{G}\n---\n{u}\n[+1 PNG to model]")
}
