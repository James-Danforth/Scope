import { useState } from "react";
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

  return (
    <div className={`shell ${open ? "shell-open" : ""}`}>
      <div
        className="panel-track"
        data-open={open ? "true" : "false"}
        aria-hidden={!open}
      >
        <div className="panel-inner">
          <div className="toolbar" role="toolbar" aria-label="Scope actions">
            <button type="button" className="tool" title="Help" aria-label="Help">
              <IconHelp />
            </button>
            <button type="button" className="tool" title="Menu" aria-label="Menu">
              <IconMenu />
            </button>
            <button type="button" className="tool tool-muted" title="Capture" aria-label="Capture">
              <IconCapture />
            </button>
          </div>
        </div>
      </div>

      <button
        type="button"
        className="orb"
        aria-expanded={open}
        aria-label={open ? "Close Scope toolbar" : "Open Scope toolbar"}
        onClick={() => setOpen((v) => !v)}
      >
        <span className="orb-inner" />
      </button>
    </div>
  );
}

export default App;
