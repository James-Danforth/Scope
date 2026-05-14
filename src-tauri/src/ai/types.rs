use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiChatParams {
    /// When omitted, uses `AI_PROVIDER` from the environment.
    pub provider: Option<String>,
    pub messages: Vec<AiMessage>,
    /// PNG path on disk — **Gemini only**: inlined as `image/png` on the last user turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    /// Additional PNG paths (after `image_path`), same semantics — vertical slices, same order as captured.
    #[serde(default)]
    pub extra_image_paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiProviderId {
    /// `POST {base}/v1/chat/completions` — OpenAI, Groq, Together, OpenRouter, etc.
    OpenAiCompat,
    Anthropic,
    Gemini,
}

impl AiProviderId {
    pub fn parse(override_provider: Option<&str>) -> Result<Self, String> {
        let raw: String = if let Some(p) = override_provider {
            p.trim().to_string()
        } else {
            std::env::var("AI_PROVIDER").map_err(|_| {
                "Set AI_PROVIDER in src-tauri/.env or pass `provider` in the request (openai_compat, anthropic, gemini)"
                    .to_string()
            })?
        };
        if raw.trim().is_empty() {
            return Err("AI provider is empty".to_string());
        }
        let s = raw.trim().to_ascii_lowercase();
        match s.as_str() {
            "openai" | "openai_compat" | "openai-compatible" | "groq" | "together"
            | "openrouter" | "mistral" | "xai" => Ok(Self::OpenAiCompat),
            "anthropic" | "claude" => Ok(Self::Anthropic),
            "gemini" | "google" => Ok(Self::Gemini),
            _ => Err(format!(
                "Unknown provider `{raw}`. Use: openai_compat, anthropic, gemini"
            )),
        }
    }
}
