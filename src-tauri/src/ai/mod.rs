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

    let has_images = params.image_path.is_some() || !params.extra_image_paths.is_empty();
    if has_images && provider != AiProviderId::Gemini {
        return Err("image attachments are only supported for provider gemini".to_string());
    }

    match provider {
        AiProviderId::OpenAiCompat => openai_compat::chat(&params.messages),
        AiProviderId::Anthropic => anthropic::chat(&params.messages),
        AiProviderId::Gemini => {
            let mut images_b64: Vec<(&str, String)> = Vec::new();
            if let Some(ref p) = params.image_path {
                let bytes =
                    std::fs::read(Path::new(p)).map_err(|e| format!("read image_path: {e}"))?;
                images_b64.push((
                    p.as_str(),
                    base64::engine::general_purpose::STANDARD.encode(bytes),
                ));
            }
            for p in &params.extra_image_paths {
                let bytes = std::fs::read(Path::new(p))
                    .map_err(|e| format!("read extra_image_paths: {e}"))?;
                images_b64.push((
                    p.as_str(),
                    base64::engine::general_purpose::STANDARD.encode(bytes),
                ));
            }
            gemini::chat(&params.messages, &images_b64)
        }
    }
}
