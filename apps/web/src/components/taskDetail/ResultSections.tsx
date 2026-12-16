import { isPlainKey } from "../../shared/ui/isPlainKey";
import { ArrowUp } from "lucide-react";
import { useLayoutEffect, useRef, useState } from "react";

/** Keep keyboard movement local to the horizontal strip, not the report. */
function revealButton(strip: HTMLElement, button: HTMLElement) {
  const left = button.offsetLeft - strip.scrollLeft;
  if (left < 0) strip.scrollLeft = button.offsetLeft;
  else if (left + button.offsetWidth > strip.clientWidth) strip.scrollLeft += left + button.offsetWidth - strip.clientWidth;
}

/** Chapters come from rendered Markdown, never code, quoted headings or raw HTML. */
export function ResultSections({ headings }: { headings: readonly HTMLElement[] }) {
  const nav = useRef<HTMLElement>(null);
  const [current, setCurrent] = useState(-1);
  useLayoutEffect(() => {
    const strip = nav.current;
    const split = strip?.closest(".bench-split");
    const reader = strip?.closest(".bench-reader");
    if (!strip || !split || !reader) return;
    let frame = 0;
    const measure = () => {
      frame = 0;
      const port = reader.clientHeight < reader.scrollHeight ? reader : split;
      const start = strip.getBoundingClientRect().bottom + 32;
      const bottom = port.getBoundingClientRect().bottom;
      const atEnd = port.scrollTop > 0 && port.scrollTop + port.clientHeight >= port.scrollHeight - 1;
      let index = -1;
      for (const [i, heading] of headings.entries()) {
        const top = heading.getBoundingClientRect().top;
        if (top > bottom) break;
        if (top <= start || atEnd) index = i;
        // A short last section may prevent aligning the focused target at the top.
        if (top >= start - 32 && heading === document.activeElement) {
          index = i;
          break;
        }
      }
      setCurrent(index);
    };
    const schedule = () => { if (!frame) frame = requestAnimationFrame(measure); };
    measure();
    reader.addEventListener("scroll", schedule, { passive: true });
    split.addEventListener("scroll", schedule, { passive: true });
    window.addEventListener("resize", schedule);
    return () => {
      cancelAnimationFrame(frame);
      reader.removeEventListener("scroll", schedule);
      split.removeEventListener("scroll", schedule);
      window.removeEventListener("resize", schedule);
    };
  }, [headings]);
  useLayoutEffect(() => {
    const strip = nav.current;
    if (!strip) return;
    const reveal = () => {
      const button = strip.querySelector<HTMLElement>("button:focus") ?? strip.querySelector<HTMLElement>('[aria-current="location"]');
      if (button) revealButton(strip, button);
      else strip.scrollLeft = 0;
    };
    reveal();
    if (typeof ResizeObserver === "undefined") return;
    const resize = new ResizeObserver(reveal);
    resize.observe(strip);
    return () => resize.disconnect();
  }, [current, headings]);

  function jump(element: HTMLElement, index: number) {
    element.tabIndex = -1;
    element.focus({ preventScroll: true });
    element.scrollIntoView({ block: "start" });
    setCurrent(index);
  }
  return (
    <div className="report-navigation">
      <button type="button" className="icon-button" aria-label="Top of deliverables" title="Top of deliverables"
        onClick={() => {
          const outputs = nav.current?.closest<HTMLElement>(".bench-outputs");
          if (outputs) jump(outputs, -1);
        }}>
        <ArrowUp size={14} aria-hidden />
      </button>
      <nav ref={nav} aria-label="Result sections" onKeyDown={event => {
        if (!isPlainKey(event)) return;
        const buttons = Array.from(event.currentTarget.querySelectorAll("button"));
        const index = buttons.findIndex(button => button === event.target);
        if (index < 0) return;
        const next = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: buttons.length - 1 }[event.key];
        if (next == null) return;
        event.preventDefault();
        buttons[next]?.focus({ preventScroll: true });
      }}>
        {headings.map((heading, index) => (
          <button key={index} type="button" title={heading.textContent || undefined}
            aria-current={current === index ? "location" : undefined}
            onFocus={event => { if (nav.current) revealButton(nav.current, event.currentTarget); }}
            onClick={() => jump(heading, index)}>
            {heading.textContent}
          </button>
        ))}
      </nav>
    </div>
  );
}
