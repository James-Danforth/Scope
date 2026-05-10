import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { MacroFlowResultPayload } from "./types";
import "./App.css";

/**
 * Standalone webview (`label: macro-result`) — wide card at screen top-right (Rust positions the window).
 */
export function MacroResultWindow() {
  const [data, setData] = useState<MacroFlowResultPayload | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<MacroFlowResultPayload>("scope:macro-flow-result", (e) => {
      setData(e.payload);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, []);

  const close = useCallback(async () => {
    try {
      await getCurrentWindow().hide();
    } catch {
      await invoke("hide_macro_result_window");
    }
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [close]);

  return (
    <div className="macro-result-root">
      {data ? (
        <aside
          className="macro-flow-panel macro-flow-panel--window"
          role="dialog"
          aria-labelledby="macro-flow-title"
          aria-modal="true"
        >
          <div className="macro-flow-head">
            <h2 id="macro-flow-title" className="macro-flow-title">
              Macro result: {data.macroName}
            </h2>
            <button
              type="button"
              className="macro-flow-close-btn"
              aria-label={`Close macro result: ${data.macroName}`}
              onClick={() => void close()}
            >
              Close
            </button>
          </div>
          <div className="macro-flow-body macro-flow-body--scroll">
            {data.captureError ? (
              <p className="macro-flow-capture-err" role="alert">
                {data.captureError}
              </p>
            ) : null}
            <div className="macro-flow-reply-block">
              <strong className="macro-flow-reply-label">Model output</strong>
              <pre className="macro-flow-reply macro-flow-reply--scroll">{data.reply}</pre>
            </div>
            <p className="macro-flow-hint sheet-muted">
              Escape or Close hides this window. Shift+Enter (global) clears on-screen highlights; when macros support
              multiple steps it will advance to the next highlighted step (auto-scroll wired later).
            </p>
          </div>
        </aside>
      ) : (
        <div className="macro-result-waiting sheet-muted">Waiting for result…</div>
      )}
    </div>
  );
}
