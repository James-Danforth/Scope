import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import "./App.css";

type OverlayBox = { label: string; x: number; y: number; w: number; h: number };
type OverlayPayload = {
  imageWidth: number;
  imageHeight: number;
  boxes: OverlayBox[];
};

export function OverlayWindow() {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [payload, setPayload] = useState<OverlayPayload | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<OverlayPayload>("scope:overlay-boxes", (e) => setPayload(e.payload)).then((fn) => {
      unlisten = fn;
    });
    return () => unlisten?.();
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

    if (!payload || payload.boxes.length === 0) return;

    const sx = w / Math.max(1, payload.imageWidth);
    const sy = h / Math.max(1, payload.imageHeight);

    ctx.lineJoin = "round";
    ctx.lineCap = "round";
    ctx.font = `${Math.round(12 * dpr)}px ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto`;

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

      if (b.label) {
        const pad = 6 * dpr;
        const text = b.label.slice(0, 48);
        const metrics = ctx.measureText(text);
        const tw = metrics.width;
        const th = 16 * dpr;
        const bx = x;
        const by = Math.max(0, y - th - 4 * dpr);

        ctx.fillStyle = "rgba(16, 20, 28, 0.82)";
        ctx.fillRect(bx, by, tw + pad * 2, th);

        ctx.strokeStyle = "rgba(110, 168, 255, 0.35)";
        ctx.lineWidth = 1 * dpr;
        ctx.strokeRect(bx + 0.5 * dpr, by + 0.5 * dpr, tw + pad * 2, th);

        ctx.fillStyle = "rgba(240, 242, 248, 0.95)";
        ctx.fillText(text, bx + pad, by + th - 4 * dpr);
      }
    }
  }, [payload]);

  return (
    <div className="overlay-root">
      <canvas ref={canvasRef} className="overlay-canvas" />
    </div>
  );
}
