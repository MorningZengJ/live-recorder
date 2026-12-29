import { useEffect, useState, type MouseEvent as ReactMouseEvent } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useTranslation } from "react-i18next";
import { Copy, Minus, Square, X } from "lucide-react";
import { api } from "../lib/ipc";
import appIcon from "../../src-tauri/icons/128x128@2x.png";

/** `null` when the UI is opened outside Tauri (e.g. plain browser dev). */
function currentWindow() {
  return isTauri() ? getCurrentWindow() : null;
}

const BUTTON_CLASS =
  "grid w-12 place-items-center text-paper/70 transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-white/30";

const INTERACTIVE_SELECTOR =
  "button, a, input, select, textarea, label, [contenteditable='true'], [role='button']";

/**
 * Custom title bar replacing the native window decorations.
 *
 * Dragging goes through the `start_window_drag` command instead of Tauri's
 * `data-tauri-drag-region`/`startDragging`: on Windows, tao's `drag_window()` latches its
 * internal `dragging` guard when the call lands after the mouse button was released (typical for
 * the first click of a double-click), which makes every later drag a no-op. The command posts the
 * native caption-drag message itself and has no such latch.
 */
export function TitleBar() {
  const { t } = useTranslation(["app", "common"]);
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    const win = currentWindow();
    if (!win) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;

    const sync = async () => {
      try {
        const value = await win.isMaximized();
        if (!disposed) setMaximized(value);
      } catch {
        // Title bar chrome is best-effort; keep the last known state.
      }
    };

    void sync();
    win
      .onResized(() => void sync())
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const minimize = () => {
    void currentWindow()
      ?.minimize()
      .catch(() => undefined);
  };

  const toggleMaximize = () => {
    const win = currentWindow();
    if (!win) return;
    void win
      .toggleMaximize()
      .then(() => win.isMaximized())
      .then((value) => setMaximized(value))
      .catch(() => undefined);
  };

  const close = () => {
    void currentWindow()
      ?.close()
      .catch(() => undefined);
  };

  const onTitleBarMouseDown = (event: ReactMouseEvent<HTMLElement>) => {
    if (event.button !== 0) return;
    if (event.target instanceof Element && event.target.closest(INTERACTIVE_SELECTOR)) return;
    if (event.detail === 2) {
      toggleMaximize();
      return;
    }
    if (!isTauri()) return;
    void api.startWindowDrag().catch(() => undefined);
  };

  const maximizeLabel = maximized ? t("app:titlebar.restore") : t("app:titlebar.maximize");

  return (
    <header
      onMouseDown={onTitleBarMouseDown}
      className="relative z-40 flex h-[var(--titlebar-height)] shrink-0 select-none items-center border-b border-white/[0.06] bg-ink-950 pl-4"
    >
      <div className="flex min-w-0 items-center gap-2.5">
        <img src={appIcon} alt="" draggable={false} className="h-[18px] w-[18px] shrink-0 select-none" />
        <span className="truncate font-display text-[11px] font-bold uppercase leading-none tracking-[0.16em] text-paper/85">
          Live Recorder
        </span>
      </div>

      <div className="ml-auto flex h-full items-stretch">
        <button
          type="button"
          aria-label={t("app:titlebar.minimize")}
          title={t("app:titlebar.minimize")}
          onClick={minimize}
          className={`${BUTTON_CLASS} hover:bg-white/[0.08] hover:text-paper`}
        >
          <Minus size={15} strokeWidth={1.6} />
        </button>
        <button
          type="button"
          aria-label={maximizeLabel}
          title={maximizeLabel}
          onClick={toggleMaximize}
          className={`${BUTTON_CLASS} hover:bg-white/[0.08] hover:text-paper`}
        >
          {maximized ? (
            <Copy size={13} strokeWidth={1.6} className="-scale-x-100" />
          ) : (
            <Square size={12} strokeWidth={1.6} />
          )}
        </button>
        <button
          type="button"
          aria-label={t("app:titlebar.close")}
          title={t("app:titlebar.close")}
          onClick={close}
          className={`${BUTTON_CLASS} hover:bg-[#e81123] hover:text-white`}
        >
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>
    </header>
  );
}
