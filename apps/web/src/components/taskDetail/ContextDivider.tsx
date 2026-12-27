import { useLayoutEffect, useRef, useState } from "react";
import { isPlainKey } from "../../shared/ui/isPlainKey";

const MIN = 248;
const MAX = 440;

/** Resize just the grid track; streaming readers keep their DOM and scroll state. */
export function ContextDivider() {
  const handle = useRef<HTMLDivElement>(null);
  const drag = useRef<{ id: number; offset: number } | null>(null);
  const [width, setWidth] = useState<number>();
  useLayoutEffect(() => {
    const context = handle.current!.previousElementSibling!;
    const measure = () => {
      const measured = Math.round(context.getBoundingClientRect().width);
      if (measured > 0) setWidth(measured);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(context);
    return () => observer.disconnect();
  }, []);

  function resize(px?: number) {
    const split = handle.current!.parentElement!;
    if (px === undefined) split.style.removeProperty("--context-width");
    else split.style.setProperty("--context-width", `${Math.max(MIN, Math.min(MAX, Math.round(px)))}px`);
  }

  return <div ref={handle} className="context-divider" role="separator" tabIndex={0}
    aria-label="Resize task context" aria-orientation="vertical"
    aria-valuemin={MIN} aria-valuemax={MAX} aria-valuenow={width} aria-valuetext={width == null ? undefined : `${width} pixels`}
    title="Drag or use ← / → to resize. Double-click or press Enter to reset."
    onPointerDown={event => {
      if (event.button !== 0 || !event.isPrimary) return;
      const node = event.currentTarget;
      node.setPointerCapture(event.pointerId);
      drag.current = { id: event.pointerId, offset: event.clientX - node.previousElementSibling!.getBoundingClientRect().width };
    }}
    onPointerMove={event => {
      if (drag.current && drag.current.id === event.pointerId) resize(event.clientX - drag.current.offset);
    }}
    onPointerUp={() => { drag.current = null; }}
    onPointerCancel={() => { drag.current = null; }}
    onLostPointerCapture={() => { drag.current = null; }}
    onDoubleClick={() => resize()}
    onKeyDown={event => {
      if (!isPlainKey(event)) return;
      const current = event.currentTarget.previousElementSibling!.getBoundingClientRect().width;
      switch (event.key) {
        case "ArrowLeft": resize(current - 16); break;
        case "ArrowRight": resize(current + 16); break;
        case "Home": resize(MIN); break;
        case "End": resize(MAX); break;
        case "Enter": resize(); break;
        default: return;
      }
      event.preventDefault();
    }} />;
}
