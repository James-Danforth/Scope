import { useEffect, useRef, useState, type CSSProperties } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AiChatParams, MacroBusyPayload, MacroDef } from "./types";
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

function IconSettings() {
  return (
    <svg className="tool-icon" viewBox="0 0 24 24" aria-hidden="true">
      <path
        fill="none"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
        strokeLinejoin="round"
        d="M10.6 4.6h2.8l.5 2a6.4 6.4 0 011.6.7l1.8-1.1 2 2-1.1 1.8c.3.5.5 1 .7 1.6l2 .5v2.8l-2 .5a6.4 6.4 0 01-.7 1.6l1.1 1.8-2 2-1.8-1.1c-.5.3-1 .5-1.6.7l-.5 2h-2.8l-.5-2a6.4 6.4 0 01-1.6-.7l-1.8 1.1-2-2 1.1-1.8a6.4 6.4 0 01-.7-1.6l-2-.5v-2.8l2-.5c.2-.6.4-1.1.7-1.6L4.7 8.2l2-2 1.8 1.1c.5-.3 1-.5 1.6-.7l.5-2z"
      />
      <circle cx="12" cy="12" r="2.8" fill="none" stroke="currentColor" strokeWidth="1.75" />
    </svg>
  );
}

function App() {
  const [open, setOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [macros, setMacros] = useState<MacroDef[]>([]);
  const [menuLoaded, setMenuLoaded] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const [capturesDir, setCapturesDir] = useState<string | null>(null);
  const [aiTestPrompt, setAiTestPrompt] = useState("Say hello in one short sentence.");
  const [aiTestReply, setAiTestReply] = useState<string | null>(null);
  const [aiTestError, setAiTestError] = useState<string | null>(null);
  const [aiTestBusy, setAiTestBusy] = useState(false);
  const [macroBusy, setMacroBusy] = useState(false);
  const [macroProgress, setMacroProgress] = useState<number | null>(null);
  const [macroPhase, setMacroPhase] = useState<string | null>(null);

  const dialogOpen = helpOpen || menuOpen || settingsOpen;

  const orbRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const sheetRef = useRef<HTMLElement>(null);
  const menuBodyRef = useRef<HTMLDivElement>(null);
  const scrollToNewMacroRef = useRef(false);
  useOverlayClickThrough(orbRef, panelRef, sheetRef, open, dialogOpen);

  useEffect(() => {
    let unlistenBusy: (() => void) | undefined;
    void listen<MacroBusyPayload>("scope:macro-busy", (e) => {
      const { busy, progress, phase } = e.payload;
      setMacroBusy(busy);
      setMacroProgress(busy && progress != null ? progress : null);
      setMacroPhase(busy && phase ? phase : null);
    }).then((fn) => {
      unlistenBusy = fn;
    });
    return () => {
      unlistenBusy?.();
    };
  }, []);

  useEffect(() => {
    let unlistenErr: (() => void) | undefined;
    void listen<string>("scope:macro-flow-window-error", (e) => {
      setToast(e.payload);
      window.setTimeout(() => {
        setToast((t) => (t === e.payload ? null : t));
      }, 8000);
    }).then((fn) => {
      unlistenErr = fn;
    });
    return () => {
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
          const next = list.map((row) => ({
            ...row,
            shortcut: row.shortcut ?? "",
            trigger: row.trigger ?? "",
          }));
          setMacros(next);
          setMenuLoaded(true);
          // Apply shortcuts immediately so existing macros work without pressing Save.
          void invoke("apply_macro_hotkeys", { macros: next });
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

  // Live hotkey updates while editing (does not persist until Save).
  const shortcutsKey = macros.map((m) => `${m.id}:${(m.shortcut || "").trim()}`).join("|");
  useEffect(() => {
    if (!menuOpen || !menuLoaded) return;
    const t = window.setTimeout(() => {
      void invoke("apply_macro_hotkeys", { macros }).catch((e) => setToast(String(e)));
    }, 450);
    return () => window.clearTimeout(t);
  }, [menuOpen, menuLoaded, shortcutsKey]);

  useEffect(() => {
    if (!scrollToNewMacroRef.current) return;
    scrollToNewMacroRef.current = false;
    const body = menuBodyRef.current;
    if (!body) return;

    const frame = window.requestAnimationFrame(() => {
      body.scrollTo({ top: body.scrollHeight, behavior: "smooth" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [macros.length]);

  useEffect(() => {
    if (!settingsOpen) {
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
  }, [settingsOpen]);

  useEffect(() => {
    if (!dialogOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setHelpOpen(false);
        setMenuOpen(false);
        setSettingsOpen(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dialogOpen]);

  const saveMacrosDisk = async (next: MacroDef[]) => {
    try {
      await invoke("save_macros", { macros: next });
      setMacros(next);
      setToast("Macros saved; hotkeys updated.");
      window.setTimeout(
        () => setToast((t) => (t === "Macros saved; hotkeys updated." ? null : t)),
        2400,
      );
    } catch (e) {
      setToast(String(e));
    }
  };

  const addMacro = () => {
    const id =
      typeof crypto !== "undefined" && "randomUUID" in crypto
        ? crypto.randomUUID()
        : `macro-${Date.now()}`;
    scrollToNewMacroRef.current = true;
    setMacros((m) => [
      ...m,
      {
        id,
        name: "New macro",
        description: "",
        shortcut: "",
        mode: "read",
        scrollCapture: false,
      },
    ]);
  };

  const removeMacro = (id: string) => {
    setMacros((m) => m.filter((x) => x.id !== id));
  };

  const patchMacro = (id: string, patch: Partial<Omit<MacroDef, "id">>) => {
    setMacros((m) => m.map((row) => (row.id === id ? { ...row, ...patch } : row)));
  };

  const quitApp = async () => {
    try {
      await invoke("quit_app");
    } catch (e) {
      setToast(String(e));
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
              Scope sits on your desktop as a small lens. Use the toolbar to open help, edit
              macros, or check app settings without leaving the app you are in.
            </p>
            <p>
              <strong>Macros</strong> — In <strong>Menu</strong>, each row has a name, a definition
              (what to ask), and a mode. Set a <strong>global hotkey per macro</strong> (for example{" "}
              <kbd className="kbd-hint">ctrl</kbd>+<kbd className="kbd-hint">shift</kbd>+
              <kbd className="kbd-hint">m</kbd>). Pressing that chord captures the screen and sends
              guardrails + your text + PNG to <strong>Gemini</strong> (
              <code>GEMINI_API_KEY</code> in <code>src-tauri/.env</code>), then opens the{" "}
              <strong>wide result window</strong>. Hotkeys are saved to disk with{" "}
              <strong>Save</strong> and persist across restarts. API traffic does not show in the
              consumer Gemini chat site.
            </p>
            <p>
              <strong>Hotkeys</strong> — Empty hotkey = disabled. No two macros can share the same
              chord. Spaces and capitals are okay; Scope normalizes them on save. Avoid{" "}
              <code>ctrl+alt+…</code> on Windows (often eaten as AltGr).
            </p>
            <p>
              <strong>Shift+Enter</strong> — While Scope is <em>scrolling to capture</em> a long page,
              this stops capture early. After highlights appear, the same chord advances to the next
              highlight group and scrolls the document to that slice (last step dismisses).
            </p>
            <p>
              <strong>Menu</strong> is where you edit macros. <strong>Settings</strong> shows app
              paths and diagnostics such as the model test.
            </p>

            <section className="help-guide" aria-labelledby="help-prompts-title">
              <h3 id="help-prompts-title" className="help-guide-title">
                Writing good macro instructions
              </h3>
              <p>
                The <strong>Instructions</strong> field in Menu is the Task you send to the model
                with each capture. Clear instructions matter more than the macro name. Scope adds
                system rules for JSON output and for <strong>Read</strong> vs <strong>Edit</strong>{" "}
                mode — your text should say <em>what</em> you want, not how to format JSON.
              </p>

              <h4 className="help-guide-subtitle">Read mode</h4>
              <p>Use when you want explanations, summaries, or highlights — no automatic typing.</p>
              <ul className="help-guide-list">
                <li>
                  Say what to focus on: “the email draft in the composer,” “the error dialog,” “the
                  selected paragraph.”
                </li>
                <li>
                  Say how many highlights if it matters: “flag exactly two unclear sentences,” “top
                  three risks.”
                </li>
                <li>
                  Say what to ignore: “ignore the inbox list,” “ignore the IDE sidebar.”
                </li>
              </ul>
              <p className="help-example-label">Strong example</p>
              <pre className="help-example help-example--good">
                {`Summarize the visible Google Doc in 3 sentences. Highlight the title and one sentence that states the main claim. Ignore the menu bar and comments sidebar.`}
              </pre>
              <p className="help-example-label">Weak example</p>
              <pre className="help-example help-example--weak">
                {`Analyze this.`}
              </pre>

              <h4 className="help-guide-subtitle">Edit mode</h4>
              <p>
                Use when you want typo fixes or rewrites you can <strong>Execute</strong> after
                reviewing suggestions. The model must quote text exactly as it appears on screen.
              </p>
              <ul className="help-guide-list">
                <li>
                  Name the kind of edit: proofread, fix placeholders, tighten tone, replace
                  bracketed markers.
                </li>
                <li>
                  Limit scope: “document body only,” “subject line only,” “do not change
                  signatures.”
                </li>
                <li>
                  For long pages, turn on <strong>Scroll capture</strong> and mention the long
                  document so the model uses all slices.
                </li>
              </ul>
              <p className="help-example-label">Strong example</p>
              <pre className="help-example help-example--good">
                {`Proofread the visible document body for typos and grammar. Fix bracketed placeholders like [Replace this]. Do not edit headers, footers, or UI chrome.`}
              </pre>
              <p className="help-example-label">Weak example</p>
              <pre className="help-example help-example--weak">
                {`Make it better.`}
              </pre>

              <h4 className="help-guide-subtitle">Quick checklist</h4>
              <ul className="help-guide-list">
                <li>
                  <strong>Specific</strong> — what region, what outcome, what to skip.
                </li>
                <li>
                  <strong>Bounded</strong> — how many items or how deep (short summary vs detailed).
                </li>
                <li>
                  <strong>Visible</strong> — only ask about text or UI that is on screen (scroll or
                  resize first if needed).
                </li>
                <li>
                  <strong>Plain language</strong> — no JSON field names required; Scope handles the
                  response format.
                </li>
              </ul>
            </section>
          </div>
        </aside>
      ) : null}

      {settingsOpen ? (
        <aside
          ref={sheetRef}
          className="side-sheet"
          role="dialog"
          aria-modal="true"
          aria-labelledby="settings-title"
        >
          <div className="sheet-head">
            <h2 id="settings-title" className="sheet-title">
              Settings
            </h2>
            <div className="sheet-head-actions">
              <button type="button" className="sheet-quit" onClick={() => void quitApp()}>
                Quit
              </button>
              <button type="button" className="sheet-close" onClick={() => setSettingsOpen(false)}>
                Close
              </button>
            </div>
          </div>
          <div className="sheet-body sheet-scroll">
            <p className="sheet-lead">
              Configure and verify Scope’s local setup. Changes to <code>src-tauri/.env</code>{" "}
              require restarting the app.
            </p>
            <p className="help-path">
              <strong>Capture folder</strong>
              {capturesDir ? (
                <code className="path-block">{capturesDir}</code>
              ) : (
                <span className="sheet-muted"> Loading…</span>
              )}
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
            <div className="sheet-head-actions">
              <button
                type="button"
                className="btn-secondary"
                disabled={!menuLoaded}
                onClick={() => addMacro()}
              >
                Add Macro
              </button>
              <button
                type="button"
                className="btn-primary"
                disabled={!menuLoaded}
                onClick={() => void saveMacrosDisk(macros)}
              >
                Save
              </button>
              <button type="button" className="sheet-close" onClick={() => setMenuOpen(false)}>
                Close
              </button>
            </div>
          </div>
          <div ref={menuBodyRef} className="sheet-body sheet-scroll">
            {!menuLoaded ? (
              <p className="sheet-muted">Loading…</p>
            ) : (
              <>
                <div className="macro-list">
                  {macros.map((m) => (
                    <div key={m.id} className="macro-card">
                      <div className="macro-card-head">
                        <label className="macro-name-field">
                          <span>Macro name</span>
                          <input
                            value={m.name}
                            placeholder="Name this macro"
                            onChange={(e) => patchMacro(m.id, { name: e.target.value })}
                          />
                        </label>
                        <button
                          type="button"
                          className="btn-danger btn-danger--compact"
                          onClick={() => removeMacro(m.id)}
                        >
                          Remove
                        </button>
                      </div>

                      <label className="field macro-definition-field">
                        <span>Instructions</span>
                        <textarea
                          rows={4}
                          value={m.description}
                          placeholder="What to do with the capture — see Help → Writing good macro instructions"
                          onChange={(e) => patchMacro(m.id, { description: e.target.value })}
                        />
                      </label>

                      <div className="macro-meta-grid">
                        <fieldset className="mode-choice-group">
                          <legend>Mode</legend>
                          <label className="mode-choice">
                            <input
                              type="radio"
                              name={`mode-${m.id}`}
                              value="read"
                              checked={(m.mode ?? "read") === "read"}
                              onChange={() => patchMacro(m.id, { mode: "read" })}
                            />
                            <span>Read Only Mode</span>
                          </label>
                          <label className="mode-choice">
                            <input
                              type="radio"
                              name={`mode-${m.id}`}
                              value="editSuggestion"
                              checked={m.mode === "editSuggestion"}
                              onChange={() => patchMacro(m.id, { mode: "editSuggestion" })}
                            />
                            <span>Edit Mode</span>
                          </label>
                        </fieldset>
                        <label className="field macro-hotkey-field">
                          <span>Hotkey</span>
                          <input
                            value={m.shortcut}
                            placeholder="Ctrl + Shift + M"
                            spellCheck={false}
                            autoCapitalize="off"
                            onChange={(e) => patchMacro(m.id, { shortcut: e.target.value })}
                          />
                        </label>
                      </div>

                      <label className="macro-toggle-row">
                        <input
                          type="checkbox"
                          checked={m.scrollCapture === true}
                          onChange={(e) =>
                            patchMacro(m.id, { scrollCapture: e.target.checked })
                          }
                        />
                        <span className="macro-toggle-copy">
                          <span className="macro-toggle-title">Scroll capture</span>
                          <span className="sheet-muted macro-scroll-hint">
                            Captures long pages as multiple vertical slices.
                          </span>
                        </span>
                      </label>
                    </div>
                  ))}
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
                setSettingsOpen(false);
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
                setSettingsOpen(false);
                setMenuOpen(true);
              }}
            >
              <IconMenu />
            </button>
            <button
              type="button"
              className="tool"
              title="Settings"
              aria-label="Settings"
              onClick={() => {
                setHelpOpen(false);
                setMenuOpen(false);
                setSettingsOpen(true);
              }}
            >
              <IconSettings />
            </button>
          </div>
        </div>
      </div>

      <button
        ref={orbRef}
        type="button"
        className={`orb${macroBusy ? " orb--busy" : ""}${macroProgress != null ? " orb--progress" : ""}`}
        aria-expanded={open}
        aria-busy={macroBusy}
        aria-label={
          macroBusy
            ? `Scope working${macroPhase ? `: ${macroPhase}` : ""}`
            : open
              ? "Close Scope toolbar"
              : "Open Scope toolbar"
        }
        style={
          macroProgress != null
            ? ({ "--orb-progress": String(macroProgress) } as CSSProperties)
            : undefined
        }
        onClick={() => setOpen((v) => !v)}
      >
        <span className="orb-progress-ring" aria-hidden="true" />
        <span className="orb-inner" />
        {macroBusy ? <span className="orb-spinner" aria-hidden="true" /> : null}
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
