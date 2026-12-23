import { useEffect, useRef, useState, type RefObject } from "react";

// A wrapped toolbar on a short reader must leave room to inspect events.
// Once it scrolls away, the scrollport itself defines the visible top.
export function activityEdge(port: Element, controls: HTMLElement) {
  return Math.max(port.getBoundingClientRect().top, controls.getBoundingClientRect().bottom);
}

// The list is ordered, so only measure the rows on either side of the viewport.
// A collapsed group represents its full sequence range.
export function boundaryRow(rows: HTMLCollection, y: number, first: boolean): Element | null {
  let low = 0;
  let high = rows.length;
  while (low < high) {
    const mid = (low + high) >>> 1;
    const rect = rows[mid].getBoundingClientRect();
    if (first ? rect.bottom <= y : rect.top < y) low = mid + 1;
    else high = mid;
  }
  const row = rows[first ? low : low - 1];
  if (!row) return null;
  const group = row.querySelector(':scope > details[open] > :is(.activity-children, .activity-round-events), :scope > .activity-round-events');
  if (group && group.getBoundingClientRect().top < y && group.getBoundingClientRect().bottom > y) {
    return boundaryRow(group.children, y, first);
  }
  return row;
}

function boundary(rows: HTMLCollection, y: number, first: boolean) {
  const row = boundaryRow(rows, y, first);
  if (!row) return null;
  if (row.hasAttribute("data-seq")) return Number(row.getAttribute("data-seq"));
  const edge = row.getAttribute(first ? "data-first-seq" : "data-last-seq");
  if (edge != null) return Number(edge);
  const item = row.querySelector(first ? "[data-seq]" : "[data-seq]:last-child");
  return item ? Number(item.getAttribute("data-seq")) : null;
}

export function useActivityViewport(listRef: RefObject<HTMLUListElement | null>, indices: ReadonlyMap<number, number>) {
  const strip = useRef<HTMLDivElement>(null);
  const [view, setView] = useState({ first: 0, last: 0, width: 0 });
  // The list mounts after the strip. Read its ref after both siblings commit.
  useEffect(() => {
    const list = listRef.current;
    const ruler = strip.current;
    const bar = ruler?.closest<HTMLElement>(".activity-controls");
    const reader = bar?.closest(".detail-body");
    const split = bar?.closest(".bench-split");
    if (!list || !ruler || !bar || !reader) return;
    let frame = 0;
    function measure() {
      frame = 0;
      if (!list || !ruler || !bar || !reader) return;
      const port = split && getComputedStyle(reader).overflowY === "visible" ? split : reader;
      const height = bar.hasAttribute("data-flow") ? "0px" : `${bar.offsetHeight}px`;
      if (list.style.getPropertyValue("--activity-top") !== height) list.style.setProperty("--activity-top", height);
      const top = activityEdge(port, bar);
      const bottom = port.getBoundingClientRect().bottom;
      if (top >= bottom) return;
      const first = indices.get(boundary(list.children, top, true) ?? -1) ?? 0;
      const last = indices.get(boundary(list.children, bottom, false) ?? -1) ?? first;
      const width = ruler.clientWidth;
      setView(old => old.first === first && old.last === last && old.width === width ? old : { first, last, width });
    }
    const schedule = () => { if (!frame) frame = requestAnimationFrame(measure); };
    measure();
    reader.addEventListener("scroll", schedule, { passive: true });
    split?.addEventListener("scroll", schedule, { passive: true });
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(schedule);
    for (const el of [reader, split, bar, list]) if (el) observer?.observe(el);
    return () => {
      observer?.disconnect();
      cancelAnimationFrame(frame);
      reader.removeEventListener("scroll", schedule);
      split?.removeEventListener("scroll", schedule);
    };
  }, [listRef, indices]);
  return { strip, ...view };
}
