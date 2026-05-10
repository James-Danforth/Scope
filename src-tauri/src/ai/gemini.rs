use reqwest::blocking::Client;
use reqwest::Url;
use serde::Deserialize;
use serde_json::json;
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

fn to_gemini_contents(messages: &[AiMessage]) -> Result<(Vec<serde_json::Value>, Option<String>), String> {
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

pub fn chat(messages: &[AiMessage]) -> Result<String, String> {
    let key = std::env::var("GEMINI_API_KEY")
        .map_err(|_| "Missing GEMINI_API_KEY (set in src-tauri/.env)".to_string())?;
    if key.trim().is_empty() {
        return Err("GEMINI_API_KEY is empty".to_string());
    }

    let model = std::env::var("GEMINI_MODEL").unwrap_or_else(|_| "gemini-2.0-flash".to_string());
    let model = model.trim_start_matches("models/").to_string();

    let (contents, system) = to_gemini_contents(messages)?;

    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;

    let base = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    );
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
        return Err(format!("Gemini API {status}: {text}"));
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
