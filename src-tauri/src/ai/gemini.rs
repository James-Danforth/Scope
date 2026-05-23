use reqwest::blocking::Client;
use reqwest::Url;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

use super::types::AiMessage;

#[derive(Deserialize)]
struct GeminiResponse {
    candidates: Option<Vec<Candidate>>,
}

#[derive(Deserialize)]
struct Candidate {
    content: Option<Content>,
}

#[derive(Deserialize)]
struct Content {
    parts: Option<Vec<Part>>,
}

#[derive(Deserialize)]
struct Part {
    text: Option<String>,
}

fn to_gemini_contents(
    messages: &[AiMessage],
) -> Result<(Vec<serde_json::Value>, Option<String>), String> {
    let mut system_chunks: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for m in messages {
        let role = m.role.to_ascii_lowercase();
        if role == "system" {
            system_chunks.push(m.content.clone());
            continue;
        }
        let gr = match role.as_str() {
            "assistant" => "model",
            "user" => "user",
            _ => {
                return Err(format!(
                    "Gemini chat roles: system, user, assistant (got `{role}`)"
                ));
            }
        };
        out.push(json!({
            "role": gr,
            "parts": [{ "text": m.content }]
        }));
    }
    if out.is_empty() {
        return Err("Need at least one user or assistant message".to_string());
    }
    let system = if system_chunks.is_empty() {
        None
    } else {
        Some(system_chunks.join("\n\n"))
    };
    Ok((out, system))
}

/// Prefer Google’s `error.message` so the UI is not flooded with JSON.
fn gemini_http_error_message(status: reqwest::StatusCode, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(msg) = v.pointer("/error/message").and_then(|m| m.as_str()) {
            return format!("Gemini API {status}: {msg}");
        }
    }
    let short: String = body.chars().take(350).collect();
    if short.len() < body.len() {
        format!("Gemini API {status}: {short}…")
    } else {
        format!("Gemini API {status}: {short}")
    }
}

fn mime_for_image_path(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else {
        "image/png"
    }
}

fn attach_inline_image(
    contents: &mut [serde_json::Value],
    b64: &str,
    mime_type: &str,
) -> Result<(), String> {
    for entry in contents.iter_mut().rev() {
        if entry.get("role").and_then(|r| r.as_str()) != Some("user") {
            continue;
        }
        let parts = entry
            .get_mut("parts")
            .and_then(|p| p.as_array_mut())
            .ok_or_else(|| "gemini: missing parts".to_string())?;
        parts.push(json!({
            "inline_data": {
                "mime_type": mime_type,
                "data": b64
            }
        }));
        return Ok(());
    }
    Err("Gemini vision: no user turn to attach image to".to_string())
}

/// `(path, base64)` — mime type is inferred from the path extension.
pub fn chat(messages: &[AiMessage], inline_png_b64: &[(&str, String)]) -> Result<String, String> {
    let key = std::env::var("GEMINI_API_KEY")
        .map_err(|_| "Missing GEMINI_API_KEY (set in src-tauri/.env)".to_string())?;
    if key.trim().is_empty() {
        return Err("GEMINI_API_KEY is empty".to_string());
    }

    let model = std::env::var("GEMINI_MODEL").unwrap_or_else(|_| "gemini-2.5-flash".to_string());
    let model = model.trim_start_matches("models/").to_string();

    let (mut contents, system) = to_gemini_contents(messages)?;
    for (path, b64) in inline_png_b64 {
        let mime = mime_for_image_path(path);
        attach_inline_image(&mut contents, b64, mime)?;
    }

    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;

    let base =
        format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent");
    let mut url = Url::parse(&base).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("key", &key);

    let mut body = json!({ "contents": contents });
    if let Some(s) = system {
        body["systemInstruction"] = json!({ "parts": [{ "text": s }] });
    }

    let res = client
        .post(url)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .map_err(|e| e.to_string())?;

    let status = res.status();
    let text = res.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(gemini_http_error_message(status, &text));
    }

    let parsed: GeminiResponse = serde_json::from_str(&text).map_err(|e| {
        format!(
            "Failed to parse Gemini response: {e}. Body: {}",
            text.chars().take(500).collect::<String>()
        )
    })?;

    let mut out = String::new();
    if let Some(cands) = parsed.candidates {
        for c in cands {
            if let Some(content) = c.content {
                if let Some(parts) = content.parts {
                    for p in parts {
                        if let Some(t) = p.text {
                            if !out.is_empty() {
                                out.push('\n');
                            }
                            out.push_str(&t);
                        }
                    }
                }
            }
        }
    }

    if out.is_empty() {
        return Err("Empty completion from Gemini".to_string());
    }
    Ok(out)
}
