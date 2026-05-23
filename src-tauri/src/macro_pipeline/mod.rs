//! Deterministic macro pipeline: preprocess macro → preprocess images → prompts → API → postprocess.
//!
//! OCR and execute always use full-resolution captures; the model receives downscaled JPEGs by default.

mod postprocess;
mod preprocess_images;
mod preprocess_macro;
mod prompts;
mod types;

pub use postprocess::{postprocess_model_response, sanitize_model_text};
#[cfg(test)]
pub use postprocess::macro_flow_reply_text;
pub use types::PreparedPipeline;

use std::path::PathBuf;

use tauri::AppHandle;

use crate::ai::types::AiChatParams;
use crate::{CaptureMeta, MacroDef};

use types::PreparedPrompt;

impl PreparedPipeline {
    /// Run deterministic preprocessing after capture (no network I/O).
    pub fn prepare(
        app: &AppHandle,
        macro_def: MacroDef,
        ocr_slices: Vec<(PathBuf, CaptureMeta)>,
    ) -> Result<Self, String> {
        if ocr_slices.is_empty() {
            return Err("prepare: no capture slices".into());
        }

        let slice_count = ocr_slices.len();
        let (w, h) = (
            ocr_slices[0].1.image_width,
            ocr_slices[0].1.image_height,
        );

        let mut prepared_macro = preprocess_macro::preprocess_macro(macro_def, slice_count);
        prepared_macro.screenshot_px = (w, h);

        let images = preprocess_images::preprocess_images(app, &prepared_macro.def.id, &ocr_slices)?;
        prepared_macro.attached_capture_indices = images.attached_capture_indices.clone();

        let messages = prompts::build_messages(&prepared_macro);
        let log_text = prompts::build_prompt_log(&prepared_macro);
        let prompt = PreparedPrompt {
            messages,
            log_text,
        };

        Ok(Self {
            prompt,
            model_slices: images.model_slices,
            temp_paths: images.temp_paths,
        })
    }

    /// Build [`AiChatParams`] for Gemini vision (model JPEG/PNG paths only).
    pub fn ai_chat_params(&self, provider: Option<&str>) -> AiChatParams {
        let mut extra: Vec<String> = Vec::new();
        let image_path = self.model_slices.first().map(|s| s.path.to_string_lossy().into_owned());
        for s in self.model_slices.iter().skip(1) {
            extra.push(s.path.to_string_lossy().into_owned());
        }
        AiChatParams {
            provider: provider.map(String::from),
            messages: self.prompt.messages.clone(),
            image_path,
            extra_image_paths: extra,
        }
    }

    pub fn prompt_log(&self) -> &str {
        &self.prompt.log_text
    }

    /// Remove derived model images under `captures/model-prepared/`.
    pub fn cleanup(&self) {
        for p in &self.temp_paths {
            let _ = std::fs::remove_file(p);
        }
    }
}

impl Drop for PreparedPipeline {
    fn drop(&mut self) {
        self.cleanup();
    }
}
