import { useLayoutEffect, type RefObject } from "react";

function reportPort(reader: HTMLElement, split: HTMLElement) {
  return getComputedStyle(reader).overflowY === "visible" ? split : reader;
}

/** Markdown blocks stack vertically. Find the first block below the sticky
 * header, descending to the actual table row or nested list item being read. */
function readingBlock(root: Element, edge: number) {
  let parent = root;
  for (;;) {
    // Tight list items may start with inline text and links before a child list.
    const children = parent.tagName === "LI"
      ? parent.querySelectorAll(":scope > :is(ul,ol,p,blockquote,pre,.result-table-scroll)")
      : parent.children;
    let low = 0;
    let high = children.length;
    while (low < high) {
      const mid = Math.floor((low + high) / 2);
      if (children[mid].getBoundingClientRect().bottom <= edge) low = mid + 1;
      else high = mid;
    }
    const next = children[low];
    if (!next || (parent.tagName === "LI" && next.getBoundingClientRect().top > edge)) {
      return parent === root ? null : parent;
    }
    if (!next.matches("ul,ol,li,blockquote,.result-table-scroll,table,thead,tbody")) return next;
    parent = next;
  }
}

/** Retain a visible text block when reflow changes the two scrollports. */
export function reportPosition(reader: HTMLElement, split: HTMLElement) {
  const port = reportPort(reader, split);
  const saved = { top: port.scrollTop, width: reader.offsetWidth, shared: port === split };
  if (!port.scrollTop) return saved;
  const bounds = port.getBoundingClientRect();
  const header = reader.querySelector(".bench-result > .detail-section-head")?.getBoundingClientRect();
  if (header && header.top > bounds.top + 1) return saved;
  const edge = header?.bottom ?? bounds.top;
  const markdown = reader.querySelector(".bench-result .result-markdown, .round-result .result-markdown, .inbox-content > .result-markdown");
  if (!markdown || markdown.getBoundingClientRect().top > edge + 32) return saved;
  const block = readingBlock(markdown, edge);
  if (!block) return saved;
  const top = block.getBoundingClientRect().top;
  if (top > bounds.bottom) return saved;
  return { ...saved, block, offset: top - edge };
}

type Position = ReturnType<typeof reportPosition>;

function restore(reader: HTMLElement, split: HTMLElement, saved: Position) {
  const port = reportPort(reader, split);
  if (!("block" in saved) || !reader.contains(saved.block)) {
    port.scrollTop = saved.shared === (port === split) ? saved.top : 0;
    return;
  }
  const height = reader.querySelector(".bench-result > .detail-section-head")?.getBoundingClientRect().height ?? 0;
  const edge = port.getBoundingClientRect().top + height;
  const rect = saved.block.getBoundingClientRect();
  port.scrollTop += rect.top - edge - Math.max(saved.offset, 1 - rect.height);
}

/** The visible report and a report restored from another tab share the same anchor. */
export function useReportPosition(
  split: RefObject<HTMLElement | null>, selector: string | undefined, saved: Position | undefined, key: string | undefined,
) {
  useLayoutEffect(() => {
    const pane = split.current;
    if (!pane || !selector) return;
    const reader = pane.querySelector<HTMLElement>(selector);
    if (!reader) return;
    if (saved) restore(reader, pane, saved);
    let position = reportPosition(reader, pane);
    let height = pane.clientHeight;
    let frame = 0;
    const moved = () => position.width !== reader.offsetWidth || height !== pane.clientHeight ||
      position.shared !== (reportPort(reader, pane) === pane);
    const scroll = () => {
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (!moved()) position = reportPosition(reader, pane);
      });
    };
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => {
      if (!moved()) return;
      restore(reader, pane, position);
      position = reportPosition(reader, pane);
      height = pane.clientHeight;
    });
    resize?.observe(reader);
    resize?.observe(pane);
    pane.addEventListener("scroll", scroll, { passive: true });
    reader.addEventListener("scroll", scroll, { passive: true });
    return () => {
      cancelAnimationFrame(frame);
      resize?.disconnect();
      pane.removeEventListener("scroll", scroll);
      reader.removeEventListener("scroll", scroll);
    };
  }, [key, saved, selector, split]);
}
