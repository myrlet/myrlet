import { useLayoutEffect, useRef, useState } from "react";

/**
 * Measures the active `[data-active="true"]` or `[aria-selected="true"]` button
 * inside its positioned parent and renders a smooth gliding pill behind it.
 */
export function GlidingPill({ activeKey }: { readonly activeKey: string | null | undefined }) {
  const ref = useRef<HTMLSpanElement>(null);
  const [box, setBox] = useState<{ left: number; width: number } | null>(null);

  useLayoutEffect(() => {
    const parent = ref.current?.parentElement;
    if (!parent || !activeKey) {
      setBox(null);
      return;
    }
    const measure = () => {
      const target = parent.querySelector<HTMLElement>(
        'button[data-active="true"], button[aria-selected="true"], [role="menuitemradio"][data-active="true"]',
      );
      if (!target) {
        setBox(null);
        return;
      }
      const next = { left: target.offsetLeft, width: target.offsetWidth };
      setBox((prev) => (prev && prev.left === next.left && prev.width === next.width ? prev : next));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(parent);
    return () => ro.disconnect();
  }, [activeKey]);

  if (!box || box.width <= 0) return <span ref={ref} className="gliding-pill" hidden aria-hidden="true" />;
  return (
    <span
      ref={ref}
      className="gliding-pill"
      aria-hidden="true"
      style={{ width: `${box.width}px`, transform: `translateX(${box.left}px)` }}
    />
  );
}
