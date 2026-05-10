export interface MacroDef {
  id: string;
  name: string;
  trigger: string;
  description: string;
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
}

/** Emitted as `scope:macro-flow-result` after the macro hotkey. */
export interface MacroFlowResultPayload {
  macroName: string;
  promptSent: string;
  reply: string;
  captureOk: boolean;
  captureError: string | null;
}
