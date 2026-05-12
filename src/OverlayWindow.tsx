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

/** Execute button bounds as % of canvas buffer (same box as full-window canvas). */
type ExecHitPct = {
  id: number;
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

export function OverlayWindow() {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const pendingExecuteRef = useRef<number | null>(null);
  const [payload, setPayload] = useState<OverlayPayload | null>(null);
  const [execNote, setExecNote] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<number | null>(null);
  const [execHits, setExecHits] = useState<ExecHitPct[]>([]);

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
        // Remaining boxes: authoritative `scope:overlay-boxes` re-emit from Rust after session update.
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
      setExecHits([]);
      return;
    }

    const nextExecHits: ExecHitPct[] = [];

    const sx = w / Math.max(1, payload.imageWidth);
    const sy = h / Math.max(1, payload.imageHeight);

    ctx.lineJoin = "round";
    ctx.lineCap = "round";
    const labelFont = `${Math.round(11 * dpr)}px ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto`;
    const suggFont = `${Math.round(13 * dpr)}px ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto`;
    const muteFont = `${Math.round(10 * dpr)}px ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto`;
    const recFont = `${Math.round(11 * dpr)}px ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto`;
    const execFont = `${Math.round(11 * dpr)}px ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto`;
    const pad = 6 * dpr;
    const lineH = 16 * dpr;
    const miniLineH = 13 * dpr;
    const mainLineH = 18 * dpr;
    const execW = 82 * dpr;
    const execH = 22 * dpr;
    const gap = 4 * dpr;

    for (const b of payload.boxes) {
      const x = b.x * sx;
      const y = b.y * sy;
      const bw = b.w * sx;
      const bh = b.h * sy;

      ctx.strokeStyle = "rgba(110, 168, 255, 0.35)";
      ctx.lineWidth = 6 * dpr;
      ctx.strokeRect(x, y, bw, bh);

      ctx.strokeStyle = "rgba(110, 168, 255, 0.92)";
      ctx.lineWidth = 2 * dpr;
      ctx.strokeRect(x, y, bw, bh);

      const rec = (b.recommendation ?? "").trim();
      const labelLine = b.label ? b.label.slice(0, 48) : "";
      const showChrome = payload.interactive && (labelLine || rec || b.canExecute);

      if (!showChrome) continue;

      const rep = (b.replace ?? "").trim();
      const fd = (b.find ?? "").trim();
      const suggestText = rep
        ? `→ ${rep.length > 100 ? `${rep.slice(0, 100)}…` : rep}`
        : "→ (delete highlighted text only)";
      const removesText =
        fd && b.canExecute ? `Removes: ${fd.length > 76 ? `${fd.slice(0, 76)}…` : fd}` : "";

      ctx.font = suggFont;
      const suggestW = b.canExecute ? ctx.measureText(suggestText).width : 0;
      ctx.font = muteFont;
      const removesW = removesText ? ctx.measureText(removesText).width : 0;
      ctx.font = labelFont;
      const labelW = labelLine ? ctx.measureText(labelLine).width : 0;
      ctx.font = recFont;
      const recShort = rec.slice(0, 180);
      const recW = rec ? ctx.measureText(recShort).width : 0;

      const labelRowH = labelLine ? miniLineH + gap * 0.5 : 0;
      const execMode = b.canExecute && payload.interactive;
      const mainRowH = execMode ? Math.max(execH + 4 * dpr, mainLineH) : 0;
      const findRowH = removesText ? miniLineH + gap * 0.5 : 0;
      const recRowH = rec ? lineH + gap : 0;
      const totalHeader = labelRowH + mainRowH + findRowH + recRowH;

      const headerTop = Math.max(0, y - totalHeader - 8 * dpr);

      const execRowMinW = execMode ? pad * 2 + suggestW + execW + pad * 2 : 0;
      const panelW = Math.max(bw, execRowMinW, labelW + pad * 2, removesW + pad * 2, recW + pad * 2, 64 * dpr);

      ctx.fillStyle = b.canExecute ? "rgba(22, 28, 38, 0.92)" : "rgba(16, 20, 28, 0.82)";
      ctx.fillRect(x, headerTop, panelW, totalHeader + 8 * dpr);

      ctx.strokeStyle = b.canExecute ? "rgba(180, 140, 255, 0.45)" : "rgba(110, 168, 255, 0.35)";
      ctx.lineWidth = 1 * dpr;
      ctx.strokeRect(x + 0.5 * dpr, headerTop + 0.5 * dpr, panelW, totalHeader + 8 * dpr);

      let ty = headerTop + miniLineH - 1 * dpr;
      if (labelLine && execMode) {
        ctx.font = labelFont;
        ctx.fillStyle = "rgba(180, 188, 204, 0.88)";
        ctx.fillText(labelLine, x + pad, ty);
        ty += labelRowH;
      }

      if (execMode) {
        const mainTop = headerTop + (labelLine ? labelRowH : 0) + 2 * dpr;
        const ex = x + panelW - pad - execW;
        const ey = mainTop;
        const canClick = busyId === null;
        ctx.fillStyle = canClick ? "rgba(61, 94, 255, 0.95)" : "rgba(80, 88, 110, 0.6)";
        ctx.fillRect(ex, ey, execW, execH);
        ctx.font = execFont;
        ctx.fillStyle = "rgba(255, 255, 255, 0.95)";
        ctx.fillText(busyId === b.id ? "…" : "Execute", ex + 10 * dpr, ey + 15 * dpr);

        const suggMax = ex - pad * 2 - x;
        ctx.font = suggFont;
        ctx.fillStyle = "rgba(245, 247, 252, 0.98)";
        let drawSuggest = suggestText;
        while (drawSuggest.length > 4 && ctx.measureText(drawSuggest).width > suggMax) {
          drawSuggest = `${drawSuggest.slice(0, -4)}…`;
        }
        ctx.fillText(drawSuggest, x + pad, ey + mainLineH - 3 * dpr);

        nextExecHits.push({
          id: b.id,
          left: (ex / w) * 100,
          top: (ey / h) * 100,
          width: (execW / w) * 100,
          height: (execH / h) * 100,
        });

        ty = mainTop + mainRowH;
        if (removesText) {
          ty += 2 * dpr;
          ctx.font = muteFont;
          ctx.fillStyle = "rgba(160, 168, 190, 0.9)";
          ctx.fillText(removesText, x + pad, ty + miniLineH - 2 * dpr);
          ty += findRowH;
        }
      } else if (labelLine || rec) {
        ty = Math.max(ty, headerTop + 6 * dpr);
        if (labelLine) {
          ctx.font = labelFont;
          ctx.fillStyle = "rgba(240, 242, 248, 0.95)";
          ctx.fillText(labelLine, x + pad, ty + lineH - 2 * dpr);
          ty += lineH + gap * 0.5;
        }
        if (rec) {
          ctx.font = recFont;
          ctx.fillStyle = "rgba(210, 205, 235, 0.9)";
          ctx.fillText(recShort, x + pad, ty + lineH - 2 * dpr);
        }
        continue;
      }

      if (rec) {
        ctx.font = recFont;
        ctx.fillStyle = "rgba(210, 205, 235, 0.9)";
        ty += 2 * dpr;
        ctx.fillText(recShort, x + pad, ty + lineH - 2 * dpr);
      }
    }

    setExecHits(nextExecHits);
  }, [payload, busyId]);

  return (
    <div className={`overlay-root ${payload?.interactive ? "overlay-root--interactive" : ""}`}>
      <canvas
        ref={canvasRef}
        className="overlay-canvas"
        style={{ touchAction: "none" }}
      />
      {payload?.interactive
        ? execHits.map((h) => (
            <button
              key={h.id}
              type="button"
              className="overlay-exec-hit"
              aria-label="Execute find and replace"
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
                void runExecuteById(h.id);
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
