//! Shared types for the deterministic macro → model → overlay pipeline.

use std::path::PathBuf;

use crate::ModelVisionResponse;

/// Macro after normalization (Task whitespace, trimmed name/shortcut).
#[derive(Debug, Clone)]
pub struct PreparedMacro {
    pub def: crate::MacroDef,
    /// Total PNG captures (scroll slices or single shot).
    pub slice_count: usize,
    /// Dimensions of the first capture (model images may be cropped/downscaled).
    pub screenshot_px: (u32, u32),
    /// Which capture indices (0-based) are attached to the vision API, in order.
    pub attached_capture_indices: Vec<u32>,
}

/// Path to an image encoded for the vision API (JPEG downscale or PNG passthrough).
#[derive(Debug, Clone)]
pub struct ModelImageSlice {
    pub path: PathBuf,
}

/// Derived images for the vision API (OCR keeps the original capture paths in `lib.rs`).
pub struct PreparedImages {
    pub model_slices: Vec<ModelImageSlice>,
    /// Temp files under `captures/model-prepared/` — removed on [`PreparedPipeline::cleanup`].
    pub temp_paths: Vec<PathBuf>,
    pub attached_capture_indices: Vec<u32>,
    #[allow(dead_code)]
    pub total_capture_slices: usize,
}

/// Composed prompts ready for the provider.
pub struct PreparedPrompt {
    pub messages: Vec<crate::ai::types::AiMessage>,
    pub log_text: String,
}

/// Prepared state between capture and the model call (or mock JSON).
pub struct PreparedPipeline {
    pub(crate) prompt: PreparedPrompt,
    pub(crate) model_slices: Vec<ModelImageSlice>,
    pub(crate) temp_paths: Vec<PathBuf>,
}

/// Parsed and normalized model output.
#[derive(Debug, Clone)]
pub struct PostprocessedResponse {
    pub parsed: ModelVisionResponse,
    pub reply_text: String,
}
