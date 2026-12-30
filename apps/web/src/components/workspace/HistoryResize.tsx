import { useLayoutEffect, useRef, useState } from "react";

const COLLAPSED = 40;
const MIN_OPEN = 160;

/** Keep resize frames local: a pointer move must not re-render all History rows. */
export function HistoryResize({ open, controls, onToggle, historyOnly }: {
  open: boolean;
  historyOnly: boolean;
  controls: string;
  onToggle: () => void;
}) {
  const handle = useRef<HTMLDivElement>(null);
  const [available, setAvailable] = useState(window.innerHeight);
  const [collapsed, setCollapsed] = useState(COLLAPSED);
  const [height, setHeight] = useState<number>();
  const drag = useRef<{ id: number; y: number; start: number; open: boolean; saved?: number; frame?: number } | null>(null);
  useLayoutEffect(() => {
    const grip = handle.current;
    const ledger = grip?.parentElement;
    const column = ledger?.closest<HTMLElement>(".topology-column");
    if (!grip || !ledger || !column) return;
    const measure = () => {
      setAvailable(column.clientHeight || window.innerHeight);
      setCollapsed(Math.max(COLLAPSED, parseFloat(getComputedStyle(ledger).minHeight) || 0));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(column);
    observer.observe(grip);
    return () => observer.disconnect();
  }, []);
  // Reserve a card plus chrome on normal stages; allow a shorter split in landscape.
  const reserved = historyOnly ? 150 : Math.max(150, Math.min(320, available - MIN_OPEN));
  const max = Math.max(collapsed, Math.min(Math.round(available * .65), available - reserved));
  const initial = historyOnly ? max : Math.round(available * .32);
  const clamp = (value: number) => Math.min(max, Math.max(value, MIN_OPEN));
  const now = open ? clamp(height ?? initial) : collapsed;
  useLayoutEffect(() => {
    handle.current?.parentElement?.style.setProperty("--history-height", `${now}px`);
  }, [now]);

  function finish(cancel: boolean) {
    const start = drag.current;
    if (!start) return;
    if (start.frame !== undefined) cancelAnimationFrame(start.frame);
    drag.current = null;
    if (cancel) {
      setHeight(start.saved);
      if (open !== start.open) onToggle();
    }
  }
  function resize(value: number) {
    const expand = value > collapsed;
    if (expand) setHeight(clamp(value));
    if (open !== expand) onToggle();
  }
  function dragTo(value: number) {
    const midpoint = (collapsed + Math.min(MIN_OPEN, max)) / 2;
    resize(value <= midpoint ? collapsed : value);
  }
  useLayoutEffect(() => () => {
    if (drag.current?.frame !== undefined) cancelAnimationFrame(drag.current.frame);
  }, []);
  return <div className="history-resize" ref={handle} role="separator" tabIndex={0}
    aria-label="Resize History" aria-controls={controls} aria-orientation="horizontal"
    aria-valuemin={collapsed} aria-valuemax={max} aria-valuenow={now}
    aria-valuetext={open ? `${now} pixels` : "Collapsed"}
    title="Drag or use ↑ / ↓ to resize History. Double-click or press Enter to toggle."
    onDoubleClick={onToggle}
    onKeyDown={event => {
      if (event.key === "Escape" && drag.current) finish(true);
      else if (event.key === "Enter" || event.key === " ") onToggle();
      else if (event.key === "Home") resize(collapsed);
      else if (event.key === "End") resize(max);
      else if (event.key === "ArrowUp") resize(now + 36);
      else if (event.key === "ArrowDown") resize(now <= MIN_OPEN ? collapsed : now - 36);
      else return;
      event.preventDefault();
      event.stopPropagation();
    }}
    onPointerDown={event => {
      if (event.button !== 0 || event.isPrimary === false) return;
      event.currentTarget.focus({ preventScroll: true });
      event.currentTarget.setPointerCapture(event.pointerId);
      const start = event.currentTarget.parentElement!.getBoundingClientRect().height;
      drag.current = { id: event.pointerId, y: event.clientY, start, open, saved: height };
    }}
    onPointerMove={event => {
      const start = drag.current;
      if (!start || event.pointerId !== start.id) return;
      const next = start.start + start.y - event.clientY;
      if (start.frame !== undefined) cancelAnimationFrame(start.frame);
      start.frame = requestAnimationFrame(() => dragTo(next));
    }}
    onPointerUp={event => {
      const start = drag.current;
      if (!start || event.pointerId !== start.id) return;
      finish(false);
      if (start.frame !== undefined || start.y !== event.clientY) dragTo(start.start + start.y - event.clientY);
    }}
    onLostPointerCapture={() => finish(true)} onPointerCancel={() => finish(true)} />;
}
