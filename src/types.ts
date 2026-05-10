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
}

/** Emitted as `scope:macro-flow-result` after Ctrl+Alt+Shift+C (or simulate command). */
export interface MacroFlowResultPayload {
  macroName: string;
  promptSent: string;
  reply: string;
  captureOk: boolean;
  captureError: string | null;
  mock: boolean;
}
