//! Deterministic parsing and normalization of model JSON responses.

use crate::automation::MacroMode;
use crate::{ModelBox, ModelTextAnchor, ModelVisionResponse};

use super::types::PostprocessedResponse;

const MAX_ANCHORS_READ: usize = 8;
const MAX_ANCHORS_EDIT: usize = 8;
/// OCR works best on short literals; longer `text` is usually summary paraphrase.
const MAX_ANCHOR_TEXT_CHARS: usize = 120;
/// If `text` is this long and appears inside `summary`, treat it as summary→anchor leakage.
const SUMMARY_LEAK_MIN_CHARS: usize = 48;

/// Anchor `text` copied from the model's `summary` (result panel) instead of the screenshot.
fn anchor_text_likely_from_summary(anchor_text: &str, summary: &str) -> bool {
    let t = anchor_text.trim();
    let s = summary.trim();
    if t.len() < SUMMARY_LEAK_MIN_CHARS || s.is_empty() {
        return false;
    }
    s.contains(t)
}

fn anchor_text_too_long_for_ocr(anchor_text: &str) -> bool {
    anchor_text.chars().count() > MAX_ANCHOR_TEXT_CHARS
}

fn filter_invalid_anchor_text(parsed: &mut ModelVisionResponse) {
    let summary = parsed.summary.clone();
    let before = parsed.anchors.len();
    parsed.anchors.retain(|a| {
        let t = a.text.trim();
        if t.is_empty() {
            return true;
        }
        if anchor_text_too_long_for_ocr(t) {
            eprintln!(
                "scope: dropping anchor — `text` too long for OCR ({} chars); use a short visible phrase: {:?}…",
                t.chars().count(),
                t.chars().take(48).collect::<String>()
            );
            return false;
        }
        if anchor_text_likely_from_summary(t, &summary) {
            eprintln!(
                "scope: dropping anchor — `text` matches `summary` (result-panel prose), not a screenshot quote: {:?}…",
                t.chars().take(64).collect::<String>()
            );
            return false;
        }
        true
    });
    if parsed.anchors.len() < before && mock_return_logging_enabled() {
        eprintln!(
            "scope[postprocess]: removed {} anchor(s) with invalid `text` (kept {})",
            before - parsed.anchors.len(),
            parsed.anchors.len()
        );
    }
}

fn mock_return_logging_enabled() -> bool {
    std::env::var("SCOPE_MOCK_RETURN")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        })
        .unwrap_or(false)
}

/// Strip markdown code fences and leading/trailing noise so JSON parse is stable.
pub fn sanitize_model_text(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.starts_with("```") {
        if let Some(rest) = s.strip_prefix("```") {
            let rest = rest.trim_start_matches("json").trim_start();
            if let Some(inner) = rest.strip_suffix("```") {
                s = inner.trim().to_string();
            }
        }
    }
    // If the model wrapped JSON in prose, take the outermost `{ ... }` span.
    if !s.starts_with('{') {
        if let (Some(start), Some(end)) = (s.find('{'), s.rfind('}')) {
            if start < end {
                s = s[start..=end].to_string();
            }
        }
    }
    s
}

fn trim_field(s: &str) -> String {
    s.trim().to_string()
}

fn normalize_anchor(a: &mut ModelTextAnchor, slice_count: usize, mode: MacroMode) {
    let last = slice_count.saturating_sub(1);
    a.slice_index = (a.slice_index as usize).min(last) as u32;
    a.label = trim_field(&a.label);
    a.text = trim_field(&a.text);
    a.recommendation = trim_field(&a.recommendation);
    a.find = trim_field(&a.find);
    a.replace = trim_field(&a.replace);
    if mode == MacroMode::EditSuggestion && a.find.is_empty() && !a.text.is_empty() {
        a.find = a.text.clone();
    }
}

fn normalize_box(b: &mut ModelBox, slice_count: usize) {
    let last = slice_count.saturating_sub(1);
    b.slice_index = (b.slice_index as usize).min(last) as u32;
    b.label = trim_field(&b.label);
    b.recommendation = trim_field(&b.recommendation);
    b.find = trim_field(&b.find);
    b.replace = trim_field(&b.replace);
}

fn dedupe_anchors(anchors: &mut Vec<ModelTextAnchor>) {
    let mut seen = Vec::new();
    anchors.retain(|a| {
        let key = (a.slice_index, a.text.clone());
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
}

fn cap_anchors(anchors: &mut Vec<ModelTextAnchor>, mode: MacroMode) {
    let cap = match mode {
        MacroMode::EditSuggestion => MAX_ANCHORS_EDIT,
        MacroMode::Read => MAX_ANCHORS_READ,
    };
    anchors.truncate(cap);
}

/// Normalize parsed response in-place (deterministic).
pub fn normalize_response(parsed: &mut ModelVisionResponse, slice_count: usize, mode: MacroMode) {
    parsed.summary = trim_field(&parsed.summary);
    for a in &mut parsed.anchors {
        normalize_anchor(a, slice_count, mode);
    }
    for b in &mut parsed.boxes {
        normalize_box(b, slice_count);
    }
    parsed.anchors.retain(|a| !a.text.is_empty() || !a.find.is_empty());
    filter_invalid_anchor_text(parsed);
    dedupe_anchors(&mut parsed.anchors);
    cap_anchors(&mut parsed.anchors, mode);
}

/// Text for the macro-result panel.
pub fn macro_flow_reply_text(parsed: &ModelVisionResponse, n_boxes: usize) -> String {
    let summary = parsed.summary.trim();
    let mut extras: Vec<String> = Vec::new();
    for a in &parsed.anchors {
        let s = a.recommendation.trim();
        if s.is_empty() {
            continue;
        }
        if !extras.iter().any(|e: &String| e == s) {
            extras.push(s.to_string());
        }
    }
    for b in &parsed.boxes {
        let s = b.recommendation.trim();
        if s.is_empty() {
            continue;
        }
        if !extras.iter().any(|e: &String| e == s) {
            extras.push(s.to_string());
        }
    }
    let joined = extras.join("\n\n");

    match (summary.is_empty(), joined.is_empty()) {
        (false, false) => {
            let s = summary.to_string();
            if s.contains(joined.as_str()) {
                s
            } else {
                format!("{s}\n\n{joined}")
            }
        }
        (false, true) => summary.to_string(),
        (true, false) => joined,
        (true, true) => {
            if n_boxes == 0 {
                "Model returned JSON with no summary or per-item notes.".to_string()
            } else {
                format!("{n_boxes} highlight(s).")
            }
        }
    }
}

pub fn postprocess_model_response(
    raw: &str,
    mode: MacroMode,
    slice_count: usize,
) -> Result<PostprocessedResponse, String> {
    let sanitized = sanitize_model_text(raw);
    let mut parsed: ModelVisionResponse =
        serde_json::from_str(&sanitized).map_err(|e| format!("JSON parse: {e}"))?;
    normalize_response(&mut parsed, slice_count, mode);
    let reply_text = macro_flow_reply_text(&parsed, parsed.anchors.len() + parsed.boxes.len());
    Ok(PostprocessedResponse { parsed, reply_text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::MacroMode;

    #[test]
    fn sanitize_strips_markdown_fence() {
        let raw = "```json\n{\"summary\":\"ok\",\"anchors\":[],\"boxes\":[]}\n```";
        let s = sanitize_model_text(raw);
        assert!(s.starts_with('{'));
        assert!(s.ends_with('}'));
    }

    #[test]
    fn postprocess_caps_duplicate_anchors() {
        let raw = r#"{"summary":"x","anchors":[
            {"label":"a","text":"foo","sliceIndex":0},
            {"label":"b","text":"foo","sliceIndex":0}
        ],"boxes":[]}"#;
        let p = postprocess_model_response(raw, MacroMode::Read, 1).unwrap();
        assert_eq!(p.parsed.anchors.len(), 1);
    }

    #[test]
    fn postprocess_drops_anchor_copied_from_summary() {
        let long = "The purpose of this document is to provide a long, uninterrupted stream of text.";
        let raw = format!(
            r#"{{"summary":"{long}","anchors":[{{"label":"intro","text":"{long}"}}],"boxes":[]}}"#
        );
        let p = postprocess_model_response(&raw, MacroMode::Read, 1).unwrap();
        assert!(p.parsed.anchors.is_empty());
    }

    #[test]
    fn postprocess_drops_anchor_text_over_max_length() {
        let long = "a".repeat(150);
        let raw = format!(
            r#"{{"summary":"short","anchors":[{{"label":"x","text":"{long}"}}],"boxes":[]}}"#
        );
        let p = postprocess_model_response(&raw, MacroMode::Read, 1).unwrap();
        assert!(p.parsed.anchors.is_empty());
    }

    #[test]
    fn postprocess_keeps_short_anchor_even_if_in_summary() {
        let raw = r#"{"summary":"Click Save when done.","anchors":[{"label":"btn","text":"Save"}],"boxes":[]}"#;
        let p = postprocess_model_response(raw, MacroMode::Read, 1).unwrap();
        assert_eq!(p.parsed.anchors.len(), 1);
        assert_eq!(p.parsed.anchors[0].text, "Save");
    }

    #[test]
    fn macro_flow_reply_empty_summary_uses_recommendations() {
        let parsed = ModelVisionResponse {
            summary: "   ".into(),
            anchors: vec![ModelTextAnchor {
                label: "a".into(),
                text: "x".into(),
                slice_index: 0,
                recommendation: "Note.".into(),
                find: String::new(),
                replace: String::new(),
            }],
            boxes: vec![],
        };
        assert_eq!(macro_flow_reply_text(&parsed, 1), "Note.");
    }
}
