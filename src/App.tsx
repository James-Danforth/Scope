import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AiChatParams, MacroDef } from "./types";
import { useOverlayClickThrough } from "./useOverlayClickThrough";
import "./App.css";

function IconHelp() {
  return (
    <svg className="tool-icon" viewBox="0 0 24 24" aria-hidden="true">
      <circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" strokeWidth="1.75" />
      <path
        fill="currentColor"
        d="M11.2 16.1v-1.4h1.6v1.4zm.1-3.4c0-1.9 2.4-2 2.4-3.6 0-1.2-1-1.9-2.3-1.9-1.4 0-2.4.8-2.5 2.3h1.6c0-.6.4-1 1-1 .6 0 1 .4 1 1 0 1.3-2.2 1.4-2.2 3.2z"
      />
    </svg>
  );
}

function IconMenu() {
  return (
    <svg className="tool-icon" viewBox="0 0 24 24" aria-hidden="true">
      <path fill="currentColor" d="M5 7h14v1.6H5zm0 4.2h14v1.6H5zm0 4.2h14V17H5z" />
    </svg>
  );
}

function IconCapture() {
  return (
    <svg className="tool-icon" viewBox="0 0 24 24" aria-hidden="true">
      <path
        fill="none"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinejoin="round"
        d="M7 10V8.5A1.5 1.5 0 018.5 7h1.7L11 5h2l.8 2h1.7A1.5 1.5 0 0117 8.5V10m-9 0h8a2 2 0 012 2v5a2 2 0 01-2 2H8a2 2 0 01-2-2v-5a2 2 0 012-2z"
      />
      <circle cx="12" cy="14.5" r="2.2" fill="currentColor" />
    </svg>
  );
}

function App() {
  const [open, setOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [macros, setMacros] = useState<MacroDef[]>([]);
  const [menuLoaded, setMenuLoaded] = useState(false);
  const [captureBusy, setCaptureBusy] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const [capturesDir, setCapturesDir] = useState<string | null>(null);
  const [aiTestPrompt, setAiTestPrompt] = useState("Say hello in one short sentence.");
  const [aiTestReply, setAiTestReply] = useState<string | null>(null);
  const [aiTestError, setAiTestError] = useState<string | null>(null);
  const [aiTestBusy, setAiTestBusy] = useState(false);

  const dialogOpen = helpOpen || menuOpen;

  const orbRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const sheetRef = useRef<HTMLElement>(null);
  useOverlayClickThrough(orbRef, panelRef, sheetRef, open, dialogOpen);

  useEffect(() => {
    let unlistenPressed: (() => void) | undefined;
    let unlistenErr: (() => void) | undefined;
    void listen<boolean>("scope:macro-hotkey-pressed", () => {
      setToast("Macro: capture + Gemini…");
      window.setTimeout(() => {
        setToast((t) => (t === "Macro: capture + Gemini…" ? null : t));
      }, 4000);
    }).then((fn) => {
      unlistenPressed = fn;
    });
    void listen<string>("scope:macro-flow-window-error", (e) => {
      setToast(e.payload);
      window.setTimeout(() => {
        setToast((t) => (t === e.payload ? null : t));
      }, 8000);
    }).then((fn) => {
      unlistenErr = fn;
    });
    return () => {
      unlistenPressed?.();
      unlistenErr?.();
    };
  }, []);

  useEffect(() => {
    if (!menuOpen) {
      setMenuLoaded(false);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const list = await invoke<MacroDef[]>("load_macros");
        if (!cancelled) {
          setMacros(list);
          setMenuLoaded(true);
        }
      } catch (e) {
        if (!cancelled) {
          setToast(String(e));
          setMenuOpen(false);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [menuOpen]);

  useEffect(() => {
    if (!helpOpen) {
      setCapturesDir(null);
      setAiTestReply(null);
      setAiTestError(null);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const dir = await invoke<string>("get_captures_dir");
        if (!cancelled) setCapturesDir(dir);
      } catch {
        if (!cancelled) setCapturesDir(null);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [helpOpen]);

  useEffect(() => {
    if (!dialogOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setHelpOpen(false);
        setMenuOpen(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dialogOpen]);

  const saveMacrosDisk = async (next: MacroDef[]) => {
    await invoke("save_macros", { macros: next });
    setMacros(next);
    setToast("Macros saved.");
    window.setTimeout(() => setToast((t) => (t === "Macros saved." ? null : t)), 2200);
  };

  const addMacro = () => {
    const id =
      typeof crypto !== "undefined" && "randomUUID" in crypto
        ? crypto.randomUUID()
        : `macro-${Date.now()}`;
    setMacros((m) => [
      ...m,
      {
        id,
        name: "New macro",
        trigger: "",
        description: "",
      },
    ]);
  };

  const removeMacro = (id: string) => {
    setMacros((m) => m.filter((x) => x.id !== id));
  };

  const patchMacro = (id: string, patch: Partial<Omit<MacroDef, "id">>) => {
    setMacros((m) => m.map((row) => (row.id === id ? { ...row, ...patch } : row)));
  };

  const runCapture = async () => {
    setCaptureBusy(true);
    setToast(null);
    try {
      await invoke("capture_primary_display");
    } catch (e) {
      setToast(String(e));
    } finally {
      setCaptureBusy(false);
    }
  };

  const runAiTest = async () => {
    const content = aiTestPrompt.trim() || "Hello";
    setAiTestBusy(true);
    setAiTestError(null);
    setAiTestReply(null);
    try {
      const payload: AiChatParams = {
        messages: [{ role: "user", content }],
      };
      const reply = await invoke<string>("ai_chat", { params: payload });
      setAiTestReply(reply);
    } catch (e) {
      setAiTestError(String(e));
    } finally {
      setAiTestBusy(false);
    }
  };

  return (
    <div className={`shell ${open ? "shell-open" : ""} ${dialogOpen ? "shell-dialog" : ""}`}>
      {helpOpen ? (
        <aside
          ref={sheetRef}
          className="side-sheet"
          role="dialog"
          aria-modal="true"
          aria-labelledby="help-title"
        >
          <div className="sheet-head">
            <h2 id="help-title" className="sheet-title">
              Scope
            </h2>
            <button type="button" className="sheet-close" onClick={() => setHelpOpen(false)}>
              Close
            </button>
          </div>
          <div className="sheet-body sheet-scroll">
            <p>
              Scope sits on your desktop as a small lens. Open the toolbar to capture your screen,
              then (soon) send that context to an AI without leaving the app you are in.
            </p>
            <p>
              <strong>Macro hotkey</strong>{" "}
              <kbd className="kbd-hint">Ctrl</kbd> + <kbd className="kbd-hint">Shift</kbd> +{" "}
              <kbd className="kbd-hint">M</kbd> runs the <strong>first macro</strong>: capture primary
              display, send guardrails + macro text + PNG to <strong>Gemini</strong> (
              <code>GEMINI_API_KEY</code> in <code>src-tauri/.env</code>), then open the{" "}
              <strong>wide result window</strong> at the top-right. (Uses the API — requests do not
              appear in the gemini.google.com chat UI.)
            </p>
            <p>
              <strong>Capture</strong> alone (toolbar camera) still saves{" "}
              <code>{"capture-<timestamp>.png"}</code>; files older than one week are removed when
              Scope starts.
            </p>
            <p className="help-path">
              <strong>Capture folder</strong>
              {capturesDir ? (
                <code className="path-block">{capturesDir}</code>
              ) : (
                <span className="sheet-muted"> Loading…</span>
              )}
            </p>
            <p>
              <strong>Menu</strong> is where you define macros: a name, the chord you want to show
              (for example <code>Fn + S + email</code>), and what the macro should do. Hotkey
              binding comes in a later milestone.
            </p>
            <div className="ai-test-block">
              <p className="ai-test-lead">
                <strong>Test AI</strong> — uses keys and <code>AI_PROVIDER</code> from{" "}
                <code>src-tauri/.env</code> (restart the app after editing the file).
              </p>
              <label className="field ai-test-field">
                <span>Message</span>
                <textarea
                  rows={3}
                  value={aiTestPrompt}
                  onChange={(e) => setAiTestPrompt(e.target.value)}
                  disabled={aiTestBusy}
                />
              </label>
              <button
                type="button"
                className="btn-primary"
                disabled={aiTestBusy}
                onClick={() => void runAiTest()}
              >
                {aiTestBusy ? "Sending…" : "Send to model"}
              </button>
              {aiTestError ? (
                <p className="ai-test-error" role="alert">
                  {aiTestError}
                </p>
              ) : null}
              {aiTestReply ? (
                <div className="ai-test-reply">
                  <strong>Reply</strong>
                  <pre className="ai-test-reply-body">{aiTestReply}</pre>
                </div>
              ) : null}
            </div>
          </div>
        </aside>
      ) : null}

      {menuOpen ? (
        <aside
          ref={sheetRef}
          className="side-sheet"
          role="dialog"
          aria-modal="true"
          aria-labelledby="menu-title"
        >
          <div className="sheet-head">
            <h2 id="menu-title" className="sheet-title">
              Macros
            </h2>
            <button type="button" className="sheet-close" onClick={() => setMenuOpen(false)}>
              Close
            </button>
          </div>
          <div className="sheet-body sheet-scroll">
            {!menuLoaded ? (
              <p className="sheet-muted">Loading…</p>
            ) : (
              <>
                <p className="sheet-lead">
                  The <strong>first macro in this list</strong> is used when you press{" "}
                  <kbd className="kbd-hint">Ctrl</kbd>+<kbd className="kbd-hint">Shift</kbd>+
                  <kbd className="kbd-hint">M</kbd> — screen capture, then Gemini with your macro text
                  and the PNG. Put your main macro first, then Save (<code>GEMINI_API_KEY</code> in{" "}
                  <code>src-tauri/.env</code>).
                </p>
                <div className="macro-list">
                  {macros.map((m) => (
                    <div key={m.id} className="macro-card">
                      <label className="field">
                        <span>Name</span>
                        <input
                          value={m.name}
                          onChange={(e) => patchMacro(m.id, { name: e.target.value })}
                        />
                      </label>
                      <label className="field">
                        <span>Chord / trigger (label)</span>
                        <input
                          value={m.trigger}
                          placeholder="Fn + S + email"
                          onChange={(e) => patchMacro(m.id, { trigger: e.target.value })}
                        />
                      </label>
                      <label className="field">
                        <span>Description / intent</span>
                        <textarea
                          rows={2}
                          value={m.description}
                          onChange={(e) => patchMacro(m.id, { description: e.target.value })}
                        />
                      </label>
                      <button type="button" className="btn-danger" onClick={() => removeMacro(m.id)}>
                        Remove
                      </button>
                    </div>
                  ))}
                </div>
                <div className="sheet-actions">
                  <button type="button" className="btn-secondary" onClick={() => addMacro()}>
                    Add macro
                  </button>
                  <button
                    type="button"
                    className="btn-primary"
                    onClick={() => void saveMacrosDisk(macros)}
                  >
                    Save
                  </button>
                </div>
              </>
            )}
          </div>
        </aside>
      ) : null}

      <div
        ref={panelRef}
        className="panel-track"
        data-open={open ? "true" : "false"}
        aria-hidden={!open}
      >
        <div className="panel-inner">
          <div className="toolbar" role="toolbar" aria-label="Scope actions">
            <button
              type="button"
              className="tool"
              title="Help"
              aria-label="Help"
              onClick={() => {
                setMenuOpen(false);
                setHelpOpen(true);
              }}
            >
              <IconHelp />
            </button>
            <button
              type="button"
              className="tool"
              title="Menu"
              aria-label="Menu"
              onClick={() => {
                setHelpOpen(false);
                setMenuOpen(true);
              }}
            >
              <IconMenu />
            </button>
            <button
              type="button"
              className="tool tool-muted"
              title="Capture"
              aria-label="Capture"
              disabled={captureBusy}
              onClick={() => void runCapture()}
            >
              <IconCapture />
            </button>
          </div>
        </div>
      </div>

      <button
        ref={orbRef}
        type="button"
        className="orb"
        aria-expanded={open}
        aria-label={open ? "Close Scope toolbar" : "Open Scope toolbar"}
        onClick={() => setOpen((v) => !v)}
      >
        <span className="orb-inner" />
      </button>

      {toast ? (
        <div className="toast" role="status">
          {toast}
        </div>
      ) : null}
    </div>
  );
}

export default App;
