import { useEffect, useRef } from "react";
import type { RefObject } from "react";
import { cursorPosition, getCurrentWindow } from "@tauri-apps/api/window";

/**
 * Pass mouse events through the transparent WebView except over real UI.
 * CSS `pointer-events` does not forward to the OS; Tauri `setIgnoreCursorEvents` does.
 */
export function useOverlayClickThrough(
  orbRef: RefObject<HTMLButtonElement | null>,
  panelRef: RefObject<HTMLDivElement | null>,
  sheetRef: RefObject<HTMLElement | null>,
  toolbarOpen: boolean,
  sheetOpen: boolean,
) {
  const toolbarOpenRef = useRef(toolbarOpen);
  const sheetOpenRef = useRef(sheetOpen);
  toolbarOpenRef.current = toolbarOpen;
  sheetOpenRef.current = sheetOpen;

  // One subscription; toolbarOpen/sheetOpen come from refs updated each render.
  useEffect(() => {
    let cancelled = false;
    const win = getCurrentWindow();
    let pollId: ReturnType<typeof setInterval> | null = null;
    let lastSent: boolean | null = null;

    const stopPoll = () => {
      if (pollId !== null) {
        clearInterval(pollId);
        pollId = null;
      }
    };

    const startPoll = () => {
      if (pollId !== null) return;
      pollId = setInterval(() => {
        void reconcilePhysical();
      }, 50);
    };

    const setIgnoreIfChanged = async (ignore: boolean) => {
      if (cancelled || lastSent === ignore) return;
      lastSent = ignore;
      try {
        await win.setIgnoreCursorEvents(ignore);
      } catch {
        lastSent = null;
      }
    };

    const inRect = (cx: number, cy: number, r: DOMRect) => {
      const e = 2;
      return cx >= r.left - e && cx < r.right + e && cy >= r.top - e && cy < r.bottom + e;
    };

    const pointInInteractive = (cx: number, cy: number) => {
      if (sheetOpenRef.current && sheetRef.current) {
        if (inRect(cx, cy, sheetRef.current.getBoundingClientRect())) return true;
      }
      if (orbRef.current && inRect(cx, cy, orbRef.current.getBoundingClientRect())) return true;
      if (toolbarOpenRef.current && panelRef.current) {
        if (inRect(cx, cy, panelRef.current.getBoundingClientRect())) return true;
      }
      return false;
    };

    const reconcilePhysical = async () => {
      try {
        const [inner, scale, cur] = await Promise.all([
          win.innerPosition(),
          win.scaleFactor(),
          cursorPosition(),
        ]);
        const cx = (cur.x - inner.x) / scale;
        const cy = (cur.y - inner.y) / scale;
        const hit = pointInInteractive(cx, cy);
        await setIgnoreIfChanged(!hit);
        if (hit) stopPoll();
        else startPoll();
      } catch {
        /* not Tauri / denied */
      }
    };

    const onPointerMove = (e: PointerEvent) => {
      const hit = pointInInteractive(e.clientX, e.clientY);
      void setIgnoreIfChanged(!hit);
      if (hit) stopPoll();
      else startPoll();
    };

    window.addEventListener("pointermove", onPointerMove, true);
    void reconcilePhysical();

    return () => {
      cancelled = true;
      stopPoll();
      window.removeEventListener("pointermove", onPointerMove, true);
      void win.setIgnoreCursorEvents(false).catch(() => {});
    };
  }, [orbRef, panelRef, sheetRef]);
}
