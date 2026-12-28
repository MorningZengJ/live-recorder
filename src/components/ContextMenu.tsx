import { Fragment, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { cx } from "../lib/format";

export interface ContextMenuItem {
  id: string;
  label: string;
  icon?: ReactNode;
  hint?: string;
  danger?: boolean;
  disabled?: boolean;
  separatorBefore?: boolean;
  onSelect: () => void;
}

export interface MenuAnchor {
  x: number;
  y: number;
}

interface ContextMenuProps {
  anchor: MenuAnchor;
  items: ContextMenuItem[];
  onClose: () => void;
  minWidth?: number;
  ariaLabel?: string;
}

/**
 * Custom application context menu rendered in a portal. Positions itself inside the viewport,
 * closes on outside pointer down / Escape / resize / scroll, and supports arrow-key navigation.
 */
export function ContextMenu({ anchor, items, onClose, minWidth = 208, ariaLabel }: ContextMenuProps) {
  const { t } = useTranslation("common");
  const ref = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  const [activeIndex, setActiveIndex] = useState(-1);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const itemsRef = useRef(items);
  itemsRef.current = items;
  const activeIndexRef = useRef(activeIndex);
  activeIndexRef.current = activeIndex;

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const margin = 8;
    let left = anchor.x;
    let top = anchor.y;
    if (left + rect.width > window.innerWidth - margin) {
      left = anchor.x - rect.width;
    }
    if (top + rect.height > window.innerHeight - margin) {
      top = anchor.y - rect.height;
    }
    left = Math.min(Math.max(margin, left), Math.max(margin, window.innerWidth - rect.width - margin));
    top = Math.min(Math.max(margin, top), Math.max(margin, window.innerHeight - rect.height - margin));
    setPos({ left, top });
  }, [anchor.x, anchor.y, items.length]);

  useEffect(() => {
    setActiveIndex(-1);
    const el = ref.current;
    el?.focus({ preventScroll: true });
  }, [anchor.x, anchor.y]);

  useEffect(() => {
    const onPointerDown = (event: PointerEvent) => {
      const el = ref.current;
      if (el && event.target instanceof Node && el.contains(event.target)) return;
      onCloseRef.current();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      const list = itemsRef.current;
      const enabled = list
        .map((item, index) => ({ item, index }))
        .filter((entry) => !entry.item.disabled)
        .map((entry) => entry.index);
      if (event.key === "Escape") {
        event.preventDefault();
        onCloseRef.current();
        return;
      }
      if (event.key === "Tab") {
        onCloseRef.current();
        return;
      }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        if (enabled.length === 0) return;
        const current = activeIndexRef.current;
        const posInEnabled = enabled.indexOf(current);
        let nextPos: number;
        if (posInEnabled < 0) {
          nextPos = event.key === "ArrowDown" ? 0 : enabled.length - 1;
        } else {
          nextPos =
            event.key === "ArrowDown"
              ? (posInEnabled + 1) % enabled.length
              : (posInEnabled - 1 + enabled.length) % enabled.length;
        }
        setActiveIndex(enabled[nextPos]);
        return;
      }
      if (event.key === "Home" || event.key === "End") {
        event.preventDefault();
        if (enabled.length === 0) return;
        setActiveIndex(event.key === "Home" ? enabled[0] : enabled[enabled.length - 1]);
        return;
      }
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        const index = activeIndexRef.current;
        const item = list[index];
        if (item && !item.disabled) {
          item.onSelect();
          onCloseRef.current();
        }
      }
    };
    const onResize = () => onCloseRef.current();
    const onScroll = (event: Event) => {
      const el = ref.current;
      if (el && event.target instanceof Node && el.contains(event.target)) return;
      onCloseRef.current();
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("resize", onResize);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("blur", onResize);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("resize", onResize);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("blur", onResize);
    };
  }, []);

  return createPortal(
    <div
      ref={ref}
      role="menu"
      aria-label={ariaLabel ?? t("a11y.actionsMenu")}
      tabIndex={-1}
      onContextMenu={(event) => event.preventDefault()}
      style={{
        position: "fixed",
        left: pos?.left ?? anchor.x,
        top: pos?.top ?? anchor.y,
        minWidth,
        zIndex: 90,
        visibility: pos ? "visible" : "hidden",
      }}
      className="select-none rounded-xl border border-white/[0.1] bg-ink-850/98 p-1.5 shadow-[0_24px_70px_-12px_rgba(0,0,0,0.95)] outline-none backdrop-blur-md animate-modal-in"
    >
      {items.map((item, index) => (
        <Fragment key={item.id}>
          {item.separatorBefore && <div role="separator" className="mx-1.5 my-1.5 h-px bg-white/[0.07]" />}
          <button
            type="button"
            role="menuitem"
            disabled={item.disabled}
            onMouseEnter={() => setActiveIndex(index)}
            onMouseLeave={() => setActiveIndex((current) => (current === index ? -1 : current))}
            onClick={() => {
              if (item.disabled) return;
              item.onSelect();
              onClose();
            }}
            className={cx(
              "flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-[12.5px] transition-colors",
              item.disabled
                ? "cursor-not-allowed text-muted/45"
                : item.danger
                  ? activeIndex === index
                    ? "bg-rec-500/20 text-rec-400"
                    : "text-rec-400/90 hover:bg-rec-500/15 hover:text-rec-400"
                  : activeIndex === index
                    ? "bg-white/[0.08] text-paper"
                    : "text-paper/80 hover:bg-white/[0.06] hover:text-paper",
            )}
          >
            {item.icon && <span className="grid h-4 w-4 shrink-0 place-items-center opacity-80">{item.icon}</span>}
            <span className="min-w-0 flex-1 truncate">{item.label}</span>
            {item.hint && <span className="shrink-0 font-mono text-[10px] text-muted/60">{item.hint}</span>}
          </button>
        </Fragment>
      ))}
    </div>,
    document.body,
  );
}

/** Compute a menu anchor just below/right of an element (for `⋯` buttons). */
export function anchorFromElement(el: HTMLElement): MenuAnchor {
  const rect = el.getBoundingClientRect();
  return { x: rect.right - 6, y: rect.bottom + 4 };
}
