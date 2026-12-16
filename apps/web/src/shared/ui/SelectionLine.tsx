import { useLayoutEffect, useRef } from "react";

/** Underline the selected sibling without imposing fixed widths on tabs or counts. */
export function SelectionLine({ value }: { value: string | null }) {
  const ref = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const line = ref.current;
    const group = line?.parentElement;
    if (!line || !group || !value) return;
    const buttons = Array.from(group.querySelectorAll(":scope > button"));
    const selected = buttons.find(button => button.matches('[aria-selected="true"], [aria-pressed="true"]'));
    if (!(selected instanceof HTMLElement)) return;
    const measure = () => {
      // Offset geometry stays local even as the enclosing dialog scales in.
      line.style.transform = `translateX(${selected.offsetLeft}px) scaleX(${selected.offsetWidth})`;
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(group);
    for (const button of buttons) observer.observe(button);
    return () => observer.disconnect();
  }, [value]);
  return value ? <span ref={ref} aria-hidden className="selection-line" /> : null;
}
