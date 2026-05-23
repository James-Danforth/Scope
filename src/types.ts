/** Matches Rust `automation::MacroMode` (camelCase in JSON). */
export type MacroMode = "read" | "editSuggestion";

export interface MacroDef {
  id: string;
  name: string;
  /** Legacy field from older saves; ignored in the UI. */
  trigger?: string;
  /** Intent / instructions sent to the model with the capture. */
  description: string;
  /**
   * Global hotkey for this macro (Tauri format), e.g. `ctrl+shift+m`.
   * Empty = no hotkey. Each shortcut can only be assigned to one macro.
   */
  shortcut: string;
  /**
   * `read` = capture + overlay only. `editSuggestion` = find/replace chips on the document overlay.
   * @default "read"
   */
  mode?: MacroMode;
  /**
   * Windows: wheel-scroll the foreground window and send multiple PNG slices (top to bottom). No-op on other OS (single capture).
   * @default false
   */
  scrollCapture?: boolean;
}

/** Matches Rust `AiChatParams` for `invoke("ai_chat", …)`. */
export interface AiMessage {
  role: "system" | "user" | "assistant" | string;
  content: string;
}

export interface AiChatParams {
  /** Omit to use `AI_PROVIDER` in `src-tauri/.env`. */
  provider?: string;
  messages: AiMessage[];
  /** PNG path — Gemini only; macro hotkey sets this from the latest capture. */
  imagePath?: string;
  /** Additional PNG paths after `imagePath` (scroll slices), same order as captured. */
  extraImagePaths?: string[];
}

/** Edit suggestion rows when the model returns JSON anchors with find/replace (editSuggestion macros). */
export interface EditTargetSummary {
  label: string;
  anchorText: string;
  recommendation: string;
  find: string;
  replace: string;
}

/** Emitted as `scope:macro-busy` while a macro hotkey flow runs. */
export interface MacroBusyPayload {
  busy: boolean;
  progress?: number;
  phase?: string;
}

/** Emitted as `scope:macro-flow-result` after the macro hotkey. */
export interface MacroFlowResultPayload {
  macroName: string;
  promptSent: string;
  reply: string;
  captureOk: boolean;
  captureError: string | null;
  /** Emitted after backend adds the field; treat missing as `"read"`. */
  macroMode?: MacroMode;
  /** Present when `macroMode === "editSuggestion"` and model JSON parsed. */
  editTargets?: EditTargetSummary[];
}
