//! Deterministic parsing and normalization of model JSON responses.

use crate::automation::MacroMode;
use crate::{ModelBox, ModelTextAnchor, ModelVisionResponse};

use super::types::PostprocessedResponse;

const MAX_ANCHORS_READ: usize = 8;
const MAX_ANCHORS_EDIT: usize = 8;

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

/// Normalize curly/smart quotes and odd whitespace from model output.
fn normalize_literal_field(s: &str) -> String {
    let mut t = trim_field(s);
    if t.is_empty() {
        return t;
    }
    const CURLY: [(&str, &str); 6] = [
        ("\u{2018}", "'"),
        ("\u{2019}", "'"),
        ("\u{201c}", "\""),
        ("\u{201d}", "\""),
        ("\u{2013}", "-"),
        ("\u{2014}", "-"),
    ];
    for (from, to) in CURLY {
        if t.contains(from) {
            t = t.replace(from, to);
        }
    }
    // Collapse internal runs of whitespace (OCR still matches; Execute uses original find).
    if t.chars().any(char::is_whitespace) && !t.contains('\n') {
        t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    t
}

/// When the model returns legacy pixel `boxes` with find/replace but no anchors, promote them.
fn promote_boxes_to_anchors(parsed: &mut ModelVisionResponse, mode: MacroMode) {
    if mode != MacroMode::EditSuggestion || !parsed.anchors.is_empty() {
        return;
    }
    for b in &parsed.boxes {
        let find = normalize_literal_field(&b.find);
        if find.is_empty() {
            continue;
        }
        parsed.anchors.push(ModelTextAnchor {
            label: trim_field(&b.label),
            text: find.clone(),
            slice_index: b.slice_index,
            recommendation: trim_field(&b.recommendation),
            find,
            replace: normalize_literal_field(&b.replace),
        });
    }
}

fn sync_edit_anchor_fields(a: &mut ModelTextAnchor) {
    // `text` = OCR probe; `find` = Execute selection. Keep them aligned when the model only fills one.
    if a.text.is_empty() && !a.find.is_empty() {
        a.text = a.find.clone();
    } else if a.find.is_empty() && !a.text.is_empty() {
        a.find = a.text.clone();
    } else if !a.text.is_empty()
        && !a.find.is_empty()
        && a.text != a.find
        && a.text.contains(a.find.as_str())
    {
        // Model quoted a longer phrase in `text` but a tighter span in `find` — keep both.
    } else if !a.text.is_empty() && !a.find.is_empty() && a.text != a.find {
        // Prefer `find` for OCR when they disagree (Execute target is authoritative).
        a.text = a.find.clone();
    }
}

fn normalize_anchor(a: &mut ModelTextAnchor, slice_count: usize, mode: MacroMode) {
    let last = slice_count.saturating_sub(1);
    a.slice_index = (a.slice_index as usize).min(last) as u32;
    a.label = trim_field(&a.label);
    a.text = normalize_literal_field(&a.text);
    a.recommendation = trim_field(&a.recommendation);
    a.find = normalize_literal_field(&a.find);
    a.replace = normalize_literal_field(&a.replace);

    if mode == MacroMode::EditSuggestion {
        sync_edit_anchor_fields(a);
    }
}

fn normalize_box(b: &mut ModelBox, slice_count: usize) {
    let last = slice_count.saturating_sub(1);
    b.slice_index = (b.slice_index as usize).min(last) as u32;
    b.label = trim_field(&b.label);
    b.recommendation = trim_field(&b.recommendation);
    b.find = normalize_literal_field(&b.find);
    b.replace = normalize_literal_field(&b.replace);
}

fn dedupe_anchors(anchors: &mut Vec<ModelTextAnchor>, mode: MacroMode) {
    let mut seen = Vec::new();
    anchors.retain(|a| {
        let key = if mode == MacroMode::EditSuggestion {
            (a.slice_index, a.find.clone())
        } else {
            (a.slice_index, a.text.clone())
        };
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

fn filter_edit_anchors(anchors: &mut Vec<ModelTextAnchor>) {
    let before = anchors.len();
    anchors.retain(|a| !a.find.trim().is_empty());
    let dropped_empty_find = before.saturating_sub(anchors.len());
    if dropped_empty_find > 0 {
        eprintln!(
            "scope[postprocess]: dropped {dropped_empty_find} edit anchor(s) with empty `find` (not executable)"
        );
    }

    let before = anchors.len();
    anchors.retain(|a| a.find != a.replace);
    let dropped_noop = before.saturating_sub(anchors.len());
    if dropped_noop > 0 {
        eprintln!("scope[postprocess]: dropped {dropped_noop} edit anchor(s) where find == replace (no-op)");
    }

    for a in anchors.iter() {
        if a.replace.trim().is_empty() {
            eprintln!(
                "scope[postprocess]: edit anchor {:?} has empty `replace` — Execute will delete `find` only",
                a.label
            );
        }
        if a.recommendation.trim() == a.replace.trim() && !a.replace.is_empty() {
            eprintln!(
                "scope[postprocess]: edit anchor {:?} — `recommendation` duplicates `replace`; recommendation should be rationale only",
                a.label
            );
        }
    }
}

/// Normalize parsed response in-place (deterministic).
pub fn normalize_response(parsed: &mut ModelVisionResponse, slice_count: usize, mode: MacroMode) {
    parsed.summary = trim_field(&parsed.summary);
    promote_boxes_to_anchors(parsed, mode);
    for a in &mut parsed.anchors {
        normalize_anchor(a, slice_count, mode);
    }
    for b in &mut parsed.boxes {
        normalize_box(b, slice_count);
    }
    parsed.anchors.retain(|a| !a.text.is_empty() || !a.find.is_empty());
    if mode == MacroMode::EditSuggestion {
        filter_edit_anchors(&mut parsed.anchors);
    }
    dedupe_anchors(&mut parsed.anchors, mode);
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
    fn postprocess_keeps_anchor_text_from_json_even_if_also_in_summary() {
        let raw = r#"{"summary":"Click Save when done.","anchors":[{"label":"btn","text":"Save"}],"boxes":[]}"#;
        let p = postprocess_model_response(raw, MacroMode::Read, 1).unwrap();
        assert_eq!(p.parsed.anchors.len(), 1);
        assert_eq!(p.parsed.anchors[0].text, "Save");
    }

    #[test]
    fn postprocess_accepts_replacement_alias() {
        let raw = r#"{"summary":"ok","anchors":[{"label":"a","text":"teh","find":"teh","replacement":"the"}],"boxes":[]}"#;
        let p = postprocess_model_response(raw, MacroMode::EditSuggestion, 1).unwrap();
        assert_eq!(p.parsed.anchors[0].replace, "the");
    }

    #[test]
    fn edit_syncs_text_from_find() {
        let raw = r#"{"summary":"ok","anchors":[{"label":"a","find":"teh","replace":"the"}],"boxes":[]}"#;
        let p = postprocess_model_response(raw, MacroMode::EditSuggestion, 1).unwrap();
        assert_eq!(p.parsed.anchors[0].text, "teh");
        assert_eq!(p.parsed.anchors[0].find, "teh");
    }

    #[test]
    fn edit_dedupes_by_find_not_text() {
        let raw = r#"{"summary":"ok","anchors":[
            {"label":"a","text":"foo bar","find":"foo","replace":"food","sliceIndex":0},
            {"label":"b","text":"foo","find":"foo","replace":"food","sliceIndex":0}
        ],"boxes":[]}"#;
        let p = postprocess_model_response(raw, MacroMode::EditSuggestion, 1).unwrap();
        assert_eq!(p.parsed.anchors.len(), 1);
    }

    #[test]
    fn edit_drops_noop_find_equals_replace() {
        let raw = r#"{"summary":"ok","anchors":[{"label":"a","text":"same","find":"same","replace":"same"}],"boxes":[]}"#;
        let p = postprocess_model_response(raw, MacroMode::EditSuggestion, 1).unwrap();
        assert!(p.parsed.anchors.is_empty());
    }

    #[test]
    fn edit_promotes_legacy_boxes_with_find() {
        let raw = r#"{"summary":"ok","anchors":[],"boxes":[{"label":"x","x":1,"y":2,"w":3,"h":4,"find":"[x]","replace":"y"}]}"#;
        let p = postprocess_model_response(raw, MacroMode::EditSuggestion, 1).unwrap();
        assert_eq!(p.parsed.anchors.len(), 1);
        assert_eq!(p.parsed.anchors[0].find, "[x]");
        assert_eq!(p.parsed.anchors[0].replace, "y");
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
