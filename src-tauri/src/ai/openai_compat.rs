use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

use super::types::AiMessage;

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: Msg,
}

#[derive(Deserialize)]
struct Msg {
    content: Option<String>,
}

pub fn chat(messages: &[AiMessage]) -> Result<String, String> {
    let key = std::env::var("OPENAI_API_KEY")
        .map_err(|_| "Missing OPENAI_API_KEY (set in src-tauri/.env)".to_string())?;
    if key.trim().is_empty() {
        return Err("OPENAI_API_KEY is empty".to_string());
    }

    let base = std::env::var("OPENAI_BASE_URL")
        .unwrap_or_else(|_| "https://api.openai.com/v1".to_string());
    let base = base.trim_end_matches('/').to_string();

    let model = std::env::var("OPENAI_MODEL").unwrap_or_else(|_| "gpt-4o-mini".to_string());

    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;

    let url = format!("{base}/chat/completions");
    let body = json!({
        "model": model,
        "messages": messages,
    });

    let res = client
        .post(&url)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .map_err(|e| e.to_string())?;

    let status = res.status();
    let text = res.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("OpenAI-compatible API {status}: {text}"));
    }

    let parsed: ChatResponse = serde_json::from_str(&text).map_err(|e| {
        format!(
            "Failed to parse chat response: {e}. Body: {}",
            text.chars().take(500).collect::<String>()
        )
    })?;

    parsed
        .choices
        .first()
        .and_then(|c| c.message.content.clone())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Empty completion from OpenAI-compatible API".to_string())
}
