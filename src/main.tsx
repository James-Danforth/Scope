import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { MacroResultWindow } from "./MacroResultWindow";
import { OverlayWindow } from "./OverlayWindow";

const label = getCurrentWindow().label;
const Root = label === "macro-result" ? MacroResultWindow : label === "overlay" ? OverlayWindow : App;

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Root />
  </React.StrictMode>,
);
