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
    const stop = () => line.removeAttribute("data-slide");
    const activate = (event: MouseEvent) => {
      const button = event.target instanceof Element && event.target.closest("button");
      line.toggleAttribute("data-slide", !!button && button.parentElement === group && event.detail > 0);
    };
    // Offsets stay local even when the enclosing dialog scales in. Resize and
    // wrap corrections snap; only a pointer activation opts into a slide.
    const measure = (resize: boolean) => {
      // A narrow scrolling rail must also reveal selections made without a
      // pointer, including when a count grows or the viewport shrinks.
      if (group.scrollWidth > group.clientWidth && getComputedStyle(group).overflowX === "auto") {
        selected.scrollIntoView?.({ block: "nearest", inline: "nearest" });
      }
      const y = selected.offsetTop + selected.offsetHeight - group.clientHeight;
      const transform = `translate(${selected.offsetLeft}px, ${y}px) scaleX(${selected.offsetWidth})`;
      if (line.style.transform === transform) return;
      if (resize) stop();
      line.style.transform = transform;
    };
    measure(false);
    group.addEventListener("click", activate, true);
    group.addEventListener("keydown", stop);
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(() => measure(true)) : null;
    observer?.observe(group);
    for (const button of buttons) observer?.observe(button);
    return () => {
      observer?.disconnect();
      group.removeEventListener("click", activate, true);
      group.removeEventListener("keydown", stop);
    };
  }, [value]);
  return value ? <span ref={ref} aria-hidden className="selection-line" onTransitionEnd={e => e.currentTarget.removeAttribute("data-slide")} /> : null;
}
