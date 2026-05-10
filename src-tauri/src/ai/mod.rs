//! Multi-provider chat (keys from `src-tauri/.env`).

mod anthropic;
mod gemini;
mod openai_compat;
pub mod types;

use std::path::Path;

use base64::Engine;
use types::{AiChatParams, AiProviderId};

pub fn chat(params: AiChatParams) -> Result<String, String> {
    if params.messages.is_empty() {
        return Err("messages must not be empty".to_string());
    }

    let provider = AiProviderId::parse(params.provider.as_deref())?;

    if params.image_path.is_some() && provider != AiProviderId::Gemini {
        return Err("image_path is only supported for provider gemini".to_string());
    }

    match provider {
        AiProviderId::OpenAiCompat => openai_compat::chat(&params.messages),
        AiProviderId::Anthropic => anthropic::chat(&params.messages),
        AiProviderId::Gemini => {
            let image_b64 = if let Some(ref p) = params.image_path {
                let bytes =
                    std::fs::read(Path::new(p)).map_err(|e| format!("read image_path: {e}"))?;
                Some(base64::engine::general_purpose::STANDARD.encode(bytes))
            } else {
                None
            };
            gemini::chat(&params.messages, image_b64.as_deref())
        }
    }
}
