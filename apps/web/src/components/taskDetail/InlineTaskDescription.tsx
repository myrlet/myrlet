/**
 * Inline Task Instructions section.
 *
 * The instructions body stays visible, clamped to three lines, so the Overview
 * keeps showing what the Task actually asks without dominating the column.
 * The expand control only appears when the clamp truly overflows; a
 * `ResizeObserver` re-checks on container, font, and viewport changes so a
 * short prompt never offers a no-op expansion. Copy always copies the original
 * string, never the rendered form.
 */

import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { ChevronsDownUp, ChevronsUpDown, Copy } from "lucide-react";

import { QuietLink } from "./QuietLink";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

/** True when the clamped element hides content below its visible box. */
function isOverflowingClamp(element: HTMLElement | null): boolean {
  return element !== null && element.scrollHeight > element.clientHeight + 1;
}

export function InlineTaskDescription({
  prompt,
  onCopyText,
}: {
  readonly prompt: string;
  readonly onCopyText: (label: string, value: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [overflowing, setOverflowing] = useState(false);
  const clampRef = useRef<HTMLParagraphElement | null>(null);
  const trimmed = prompt.trim();

  const measure = useCallback(() => {
    setOverflowing(isOverflowingClamp(clampRef.current));
  }, []);

  useEffect(() => {
    if (open) return;
    measure();
    const element = clampRef.current;
    if (element === null) return;
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", measure);
      return () => window.removeEventListener("resize", measure);
    }
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    document.fonts?.addEventListener("loadingdone", measure);
    return () => {
      observer.disconnect();
      document.fonts?.removeEventListener("loadingdone", measure);
    };
  }, [measure, open, trimmed]);

  if (!trimmed) return null;

  return (
    <section
      className="inline-task-desc"
      data-expanded={open ? "true" : undefined}
      aria-label="Task instructions"
    >
      <div className="inline-task-desc-head">
        <h3 className="inline-task-desc-title">Task instructions</h3>
        <QuietLink
          icon={Copy}
          title="Copy original task instructions"
          onClick={() => onCopyText("Task instructions", prompt)}
        >
          Copy
        </QuietLink>
      </div>
      {open ? (
        <div className="inline-task-desc-body">
          <Suspense fallback={<p className="inline-task-desc-fallback">{trimmed}</p>}>
            <ResultMarkdown markdown={trimmed} />
          </Suspense>
          <QuietLink
            icon={ChevronsDownUp}
            expanded={open}
            onClick={() => setOpen(false)}
          >
            Show less
          </QuietLink>
        </div>
      ) : (
        <>
          <p className="inline-task-desc-clamp" ref={clampRef}>
            {trimmed}
          </p>
          {overflowing ? (
            <QuietLink icon={ChevronsUpDown} expanded={false} onClick={() => setOpen(true)}>
              Show more
            </QuietLink>
          ) : null}
        </>
      )}
    </section>
  );
}
