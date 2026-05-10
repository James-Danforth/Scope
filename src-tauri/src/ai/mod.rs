//! Multi-provider chat (keys from `src-tauri/.env`).

mod anthropic;
mod gemini;
mod openai_compat;
pub mod types;

use types::{AiChatParams, AiProviderId};

pub fn chat(params: AiChatParams) -> Result<String, String> {
    if params.messages.is_empty() {
        return Err("messages must not be empty".to_string());
    }

    let provider = AiProviderId::parse(params.provider.as_deref())?;

    match provider {
        AiProviderId::OpenAiCompat => openai_compat::chat(&params.messages),
        AiProviderId::Anthropic => anthropic::chat(&params.messages),
        AiProviderId::Gemini => gemini::chat(&params.messages),
    }
}
