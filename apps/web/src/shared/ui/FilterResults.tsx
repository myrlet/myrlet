import { useImperativeHandle, useLayoutEffect, useRef, useState, type ReactNode, type Ref, type RefObject } from "react";

export type FilterSwitch = (detail: number) => void;

/** Keep the outgoing keyed subtree only across a deliberate empty boundary.
 * No clones, deferred state updates or motion on ordinary feed refreshes. */
export function FilterResults({ ref, scroll, ready, empty, children }: {
  ref: Ref<FilterSwitch>;
  scroll: RefObject<HTMLElement | null>;
  ready: boolean;
  empty: boolean;
  children: ReactNode;
}) {
  const root = useRef<HTMLDivElement>(null);
  const [previous, setPrevious] = useState<{ empty: boolean; content: ReactNode; top: number } | null>(null);
  useImperativeHandle(ref, () => detail => {
    // Keyboard activation or a second switch interrupts rather than queues.
    if (!detail || previous || !ready || !window.matchMedia?.("(prefers-reduced-motion: no-preference)").matches) {
      setPrevious(null);
      return;
    }
    setPrevious({ empty, content: children, top: scroll.current?.scrollTop ?? 0 });
  });
  const moving = previous && ready && previous.empty !== empty;
  useLayoutEffect(() => {
    if (!previous) return;
    if (!moving) { setPrevious(null); return; }
    const media = window.matchMedia("(prefers-reduced-motion: reduce)");
    const cancel = () => setPrevious(null);
    const node = root.current;
    const interrupt = (event: AnimationEvent) => {
      if (event.animationName === "filter-in") cancel();
    };
    media.addEventListener?.("change", cancel);
    node?.addEventListener("animationcancel", interrupt);
    return () => {
      media.removeEventListener?.("change", cancel);
      node?.removeEventListener("animationcancel", interrupt);
    };
  }, [previous, moving]);
  return <div ref={root} className="filter-results">
    {moving && previous.content != null && <div key={String(previous.empty)} className="filter-exit" inert aria-hidden="true" style={{ top: -previous.top }}
      onAnimationEnd={event => {
        if (event.target === event.currentTarget) setPrevious({ ...previous, content: null });
      }}>{previous.content}</div>}
    <div key={String(empty)} className={moving ? "filter-enter" : undefined}
      onAnimationEnd={event => {
        if (event.target === event.currentTarget) setPrevious(null);
      }}>{children}</div>
  </div>;
}
