//! Deterministic macro normalization before capture/prompt assembly.
//! User-authored `description` is the intent — mode (`read` / `editSuggestion`) shapes the system contract.

use crate::MacroDef;

use super::types::PreparedMacro;

/// Collapse whitespace deterministically (no regex — stable across platforms).
fn normalize_task_text(s: &str) -> String {
    let mut out = String::new();
    for line in s.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(t);
    }
    out
}

/// Normalize macro fields. Does not rewrite the user's Task — that is their intent.
pub fn preprocess_macro(def: MacroDef, slice_count: usize) -> PreparedMacro {
    let mut m = def;
    m.name = m.name.trim().to_string();
    if m.name.is_empty() {
        m.name = "Untitled macro".into();
    }
    m.description = normalize_task_text(&m.description);
    m.shortcut = m.shortcut.trim().to_string();

    PreparedMacro {
        def: m,
        slice_count: slice_count.max(1),
        screenshot_px: (0, 0),
        attached_capture_indices: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_task_collapses_blank_lines() {
        assert_eq!(
            normalize_task_text("  hello \n\n  world  "),
            "hello\nworld"
        );
    }

    #[test]
    fn preprocess_does_not_inject_task_text() {
        let def = MacroDef {
            id: "t".into(),
            name: "Email".into(),
            trigger: String::new(),
            description: "fix".into(),
            shortcut: String::new(),
            mode: crate::automation::MacroMode::Read,
            scroll_capture: false,
        };
        let p = preprocess_macro(def, 1);
        assert_eq!(p.def.description, "fix");
    }
}
