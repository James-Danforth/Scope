import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import "./App.css";

type OverlayBox = {
  id: number;
  label: string;
  x: number;
  y: number;
  w: number;
  h: number;
  recommendation: string;
  find: string;
  replace: string;
  canExecute: boolean;
};

type OverlayPayload = {
  imageWidth: number;
  imageHeight: number;
  interactive: boolean;
  boxes: OverlayBox[];
};

/** Execute / Deny hit targets as % of full-window overlay (matches canvas buffer). */
type ActionHit = {
  id: number;
  kind: "execute" | "deny";
  left: number;
  top: number;
  width: number;
  height: number;
};

type EditExecuteDone = {
  boxId: number;
  ok: boolean;
  error?: string;
};

function truncate(s: string, maxChars: number): string {
  const t = s.trim();
  if (t.length <= maxChars) return t;
  return `${t.slice(0, Math.max(0, maxChars - 1))}…`;
}

/** Break a single token that is wider than `maxWidth` into chunks that fit (canvas measure). */
function breakWordToFit(
  ctx: CanvasRenderingContext2D,
  word: string,
  maxWidth: number,
): string[] {
  if (word.length === 0) return [""];
  if (ctx.measureText(word).width <= maxWidth) return [word];
  const out: string[] = [];
  let rest = word;
  while (rest.length > 0) {
    let lo = 1;
    let hi = rest.length;
    let fit = 1;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      const chunk = rest.slice(0, mid);
      if (ctx.measureText(chunk).width <= maxWidth) {
        fit = mid;
        lo = mid + 1;
      } else {
        hi = mid - 1;
      }
    }
    if (fit < 1) fit = 1;
    out.push(rest.slice(0, fit));
    rest = rest.slice(fit);
  }
  return out;
}

/** Word-wrap for overlay panel text so the full string can be shown (multi-line). */
function wrapOverlaySummaryLines(
  ctx: CanvasRenderingContext2D,
  text: string,
  maxWidth: number,
): string[] {
  const words = text.trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [""];
  const lines: string[] = [];
  let current = "";
  for (const rawWord of words) {
    for (const word of breakWordToFit(ctx, rawWord, maxWidth)) {
      if (current.length === 0) {
        current = word;
        continue;
      }
      const tryLine = `${current} ${word}`;
      if (ctx.measureText(tryLine).width <= maxWidth) {
        current = tryLine;
      } else {
        lines.push(current);
        current = word;
      }
    }
  }
  if (current.length > 0) lines.push(current);
  return lines;
}

export function OverlayWindow() {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const pendingExecuteRef = useRef<number | null>(null);
  const [payload, setPayload] = useState<OverlayPayload | null>(null);
  const [execNote, setExecNote] = useState<string | null>(null);
  /** When set, both Execute and Deny are disabled for that suggestion row. */
  const [busyId, setBusyId] = useState<number | null>(null);
  const [actionHits, setActionHits] = useState<ActionHit[]>([]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<OverlayPayload>("scope:overlay-boxes", (e) => {
      setPayload(e.payload);
      setExecNote(null);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => unlisten?.();
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<EditExecuteDone>("scope:edit-execute-done", (e) => {
      const { boxId, ok, error } = e.payload;
      if (pendingExecuteRef.current !== boxId) return;
      pendingExecuteRef.current = null;
      setBusyId(null);
      if (ok) {
        setExecNote(null);
      } else if (error) {
        setExecNote(error);
      }
    }).then((fn) => {
      unlisten = fn;
    });
    return () => unlisten?.();
  }, []);

  const runExecuteById = useCallback(async (id: number) => {
    pendingExecuteRef.current = id;
    setBusyId(id);
    setExecNote(null);
    try {
      await invoke("execute_find_replace", { boxId: id });
    } catch (e) {
      pendingExecuteRef.current = null;
      setExecNote(String(e));
      setBusyId(null);
    }
  }, []);

  const runDenyById = useCallback(async (id: number) => {
    setBusyId(id);
    setExecNote(null);
    try {
      await invoke("deny_overlay_suggestion", { boxId: id });
    } catch (e) {
      setExecNote(String(e));
    } finally {
      setBusyId(null);
    }
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;

    const dpr = window.devicePixelRatio || 1;
    const w = Math.max(1, Math.floor(window.innerWidth * dpr));
    const h = Math.max(1, Math.floor(window.innerHeight * dpr));
    canvas.width = w;
    canvas.height = h;

    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    ctx.clearRect(0, 0, w, h);

    if (!payload || payload.boxes.length === 0) {
      setActionHits([]);
      return;
    }

    const nextHits: ActionHit[] = [];

    const sx = w / Math.max(1, payload.imageWidth);
    const sy = h / Math.max(1, payload.imageHeight);

    ctx.lineJoin = "round";
    ctx.lineCap = "round";

    const padX = 9 * dpr;
    const padY = 8 * dpr;
    const bodyPx = Math.round(12 * dpr);
    const smallPx = Math.round(11 * dpr);
    const bodyFont = `${bodyPx}px ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto`;
    const smallFont = `${smallPx}px ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto`;
    const btnW = 60 * dpr;
    const btnH = 24 * dpr;
    const btnGap = 6 * dpr;
    /** Space between wrapped summary and the button row. */
    const rowGap = 10 * dpr;
    const readBodyLine = Math.round(bodyPx * 1.2);
    const readSmallLine = Math.round(smallPx * 1.2);
    const readLineGap = 5 * dpr;
    const gapAboveHighlight = 8 * dpr;

    for (const b of payload.boxes) {
      const x = b.x * sx;
      const y = b.y * sy;
      const bw = b.w * sx;
      const bh = b.h * sy;

      ctx.strokeStyle = "rgba(110, 168, 255, 0.35)";
      ctx.lineWidth = 4 * dpr;
      ctx.strokeRect(x, y, bw, bh);

      ctx.strokeStyle = "rgba(110, 168, 255, 0.92)";
      ctx.lineWidth = 1.5 * dpr;
      ctx.strokeRect(x, y, bw, bh);

      const rec = (b.recommendation ?? "").trim();
      const labelLine = b.label ? b.label.slice(0, 40) : "";
      const execMode = b.canExecute && payload.interactive;
      const showReadChrome = !execMode && (labelLine || rec);

      if (execMode) {
        const fd = (b.find ?? "").trim();
        const rep = (b.replace ?? "").trim();
        const summary =
          rep.length === 0 ? `Delete: ${fd}` : `Replace with: ${rep}`;

        ctx.font = bodyFont;
        const maxPanelOuter = Math.min(Math.max(1, w - 20 * dpr), Math.max(240 * dpr, bw + padX * 2));
        const innerTextW = Math.max(56 * dpr, maxPanelOuter - padX * 2);
        const lines = wrapOverlaySummaryLines(ctx, summary, innerTextW);
        let maxLineW = 0;
        for (const ln of lines) {
          maxLineW = Math.max(maxLineW, ctx.measureText(ln).width);
        }
        /** Both buttons + gap + horizontal padding must fit inside the card. */
        const minPanelForButtons = padX * 2 + btnW * 2 + btnGap;
        const panelW = Math.min(
          w - 16 * dpr,
          Math.max(bw + padX * 2, maxLineW + padX * 2, minPanelForButtons),
        );
        const lineStep = Math.max(15 * dpr, Math.round(bodyPx * 1.28));
        const panelH = padY + lines.length * lineStep + rowGap + btnH + padY;
        let headerTop = Math.max(0, y - panelH - gapAboveHighlight);
        if (headerTop + panelH > h - gapAboveHighlight) {
          headerTop = Math.max(0, h - panelH - gapAboveHighlight);
        }

        ctx.fillStyle = "rgba(18, 22, 30, 0.94)";
        ctx.fillRect(x, headerTop, panelW, panelH);

        ctx.strokeStyle = "rgba(140, 120, 255, 0.4)";
        ctx.lineWidth = 1 * dpr;
        ctx.strokeRect(x + 0.5 * dpr, headerTop + 0.5 * dpr, panelW, panelH);

        ctx.font = bodyFont;
        ctx.fillStyle = "rgba(235, 238, 245, 0.96)";
        let textY = headerTop + padY + Math.round(bodyPx * 0.88);
        for (const ln of lines) {
          ctx.fillText(ln, x + padX, textY);
          textY += lineStep;
        }

        const btnY = headerTop + padY + lines.length * lineStep + rowGap;
        const execX = x + padX;
        const denyX = x + panelW - padX - btnW;
        const canClick = busyId === null;

        ctx.fillStyle = canClick ? "rgba(55, 88, 220, 0.95)" : "rgba(70, 76, 96, 0.65)";
        ctx.fillRect(execX, btnY, btnW, btnH);
        ctx.font = smallFont;
        ctx.fillStyle = "rgba(255, 255, 255, 0.95)";
        const btnLabelY = btnY + btnH - 6 * dpr;
        ctx.fillText(busyId === b.id ? "…" : "Execute", execX + 8 * dpr, btnLabelY);

        ctx.fillStyle = canClick ? "rgba(55, 60, 72, 0.95)" : "rgba(55, 60, 72, 0.5)";
        ctx.strokeStyle = canClick ? "rgba(200, 100, 100, 0.55)" : "rgba(120, 120, 120, 0.4)";
        ctx.lineWidth = 1 * dpr;
        ctx.fillRect(denyX, btnY, btnW, btnH);
        ctx.strokeRect(denyX + 0.5 * dpr, btnY + 0.5 * dpr, btnW - 1 * dpr, btnH - 1 * dpr);
        ctx.fillStyle = canClick ? "rgba(255, 200, 200, 0.95)" : "rgba(180, 180, 180, 0.7)";
        ctx.fillText("Deny", denyX + 14 * dpr, btnLabelY);

        nextHits.push(
          {
            id: b.id,
            kind: "execute",
            left: (execX / w) * 100,
            top: (btnY / h) * 100,
            width: (btnW / w) * 100,
            height: (btnH / h) * 100,
          },
          {
            id: b.id,
            kind: "deny",
            left: (denyX / w) * 100,
            top: (btnY / h) * 100,
            width: (btnW / w) * 100,
            height: (btnH / h) * 100,
          },
        );
      } else if (showReadChrome) {
        const recShort = truncate(rec, 100);
        ctx.font = smallFont;
        const recW = rec ? ctx.measureText(recShort).width + padX * 2 : 0;
        ctx.font = bodyFont;
        const lw = labelLine ? ctx.measureText(labelLine).width + padX * 2 : 0;
        const useW = Math.max(bw, lw, recW, 100 * dpr);
        let readPanelH = padY;
        if (labelLine) readPanelH += readBodyLine;
        if (labelLine && rec) readPanelH += readLineGap;
        if (rec) readPanelH += readSmallLine;
        readPanelH += padY;
        const panelH = readPanelH;
        let headerTop = Math.max(0, y - panelH - gapAboveHighlight);
        if (headerTop + panelH > h - gapAboveHighlight) {
          headerTop = Math.max(0, h - panelH - gapAboveHighlight);
        }
        ctx.fillStyle = "rgba(16, 20, 28, 0.82)";
        ctx.fillRect(x, headerTop, useW, panelH);
        ctx.strokeStyle = "rgba(110, 168, 255, 0.35)";
        ctx.lineWidth = 1 * dpr;
        ctx.strokeRect(x + 0.5 * dpr, headerTop + 0.5 * dpr, useW, panelH);

        let ty = headerTop + padY + Math.round(bodyPx * 0.88);
        if (labelLine) {
          ctx.font = bodyFont;
          ctx.fillStyle = "rgba(240, 242, 248, 0.95)";
          ctx.fillText(labelLine, x + padX, ty);
          ty += readBodyLine;
        }
        if (rec) {
          if (labelLine) ty += readLineGap;
          ctx.font = smallFont;
          ctx.fillStyle = "rgba(210, 205, 235, 0.9)";
          ctx.fillText(recShort, x + padX, ty);
        }
      }
    }

    setActionHits(nextHits);
  }, [payload, busyId]);

  return (
    <div className={`overlay-root ${payload?.interactive ? "overlay-root--interactive" : ""}`}>
      <canvas
        ref={canvasRef}
        className="overlay-canvas"
        style={{ touchAction: "none" }}
      />
      {payload?.interactive
        ? actionHits.map((h) => (
            <button
              key={`${h.id}-${h.kind}`}
              type="button"
              className={`overlay-action-hit overlay-action-hit--${h.kind}`}
              aria-label={h.kind === "execute" ? "Apply suggestion" : "Dismiss suggestion"}
              style={{
                left: `${h.left}%`,
                top: `${h.top}%`,
                width: `${h.width}%`,
                height: `${h.height}%`,
              }}
              disabled={busyId !== null}
              onPointerDown={(e) => {
                e.preventDefault();
                e.stopPropagation();
                if (busyId !== null) return;
                if (h.kind === "execute") void runExecuteById(h.id);
                else void runDenyById(h.id);
              }}
            />
          ))
        : null}
      {execNote ? (
        <div className="overlay-exec-toast" role="alert">
          {execNote}
        </div>
      ) : null}
    </div>
  );
}
