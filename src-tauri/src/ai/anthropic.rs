use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

use super::types::AiMessage;

#[derive(Deserialize)]
struct MessagesResponse {
    content: Vec<ContentBlock>,
}

#[derive(Deserialize)]
struct ContentBlock {
    #[serde(rename = "type")]
    block_type: String,
    text: Option<String>,
}

pub fn chat(messages: &[AiMessage]) -> Result<String, String> {
    let key = std::env::var("ANTHROPIC_API_KEY")
        .map_err(|_| "Missing ANTHROPIC_API_KEY (set in src-tauri/.env)".to_string())?;
    if key.trim().is_empty() {
        return Err("ANTHROPIC_API_KEY is empty".to_string());
    }

    let model = std::env::var("ANTHROPIC_MODEL")
        .unwrap_or_else(|_| "claude-3-5-haiku-20241022".to_string());

    let mut system_parts: Vec<String> = Vec::new();
    let mut api_messages = Vec::new();
    for m in messages {
        let role = m.role.to_ascii_lowercase();
        if role == "system" {
            system_parts.push(m.content.clone());
            continue;
        }
        if role != "user" && role != "assistant" {
            return Err(format!(
                "Anthropic only supports user/assistant in messages (got role `{role}`)"
            ));
        }
        api_messages.push(json!({
            "role": role,
            "content": m.content,
        }));
    }

    if api_messages.is_empty() {
        return Err("Anthropic needs at least one user or assistant message".to_string());
    }

    let mut body = json!({
        "model": model,
        "max_tokens": 4096,
        "messages": api_messages,
    });

    if !system_parts.is_empty() {
        body["system"] = json!(system_parts.join("\n\n"));
    }

    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;

    let res = client
        .post("https://api.anthropic.com/v1/messages")
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .map_err(|e| e.to_string())?;

    let status = res.status();
    let text = res.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("Anthropic API {status}: {text}"));
    }

    let parsed: MessagesResponse = serde_json::from_str(&text).map_err(|e| {
        format!(
            "Failed to parse Anthropic response: {e}. Body: {}",
            text.chars().take(500).collect::<String>()
        )
    })?;

    let mut out = String::new();
    for block in parsed.content {
        if block.block_type == "text" {
            if let Some(t) = block.text {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&t);
            }
        }
    }

    if out.is_empty() {
        return Err("Empty completion from Anthropic".to_string());
    }
    Ok(out)
}
