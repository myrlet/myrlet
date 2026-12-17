import { WorkerMark } from "./WorkerMark";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { workerLabel } from "../../model/workerPresence";
import { workerOsFamily } from "../../model/workerInventory";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { TaskStatusIcon } from "../StatusBadge";

/** Jump across overflowing lanes without changing the task filter or selection. */
export function LaneNavigation({ columns, lanes, waiting }: {
  columns: RefObject<HTMLDivElement | null>;
  lanes: readonly { worker: WorkerRecord; claims: readonly SnapshotTaskSummary[] }[];
  waiting: number;
}) {
  const nav = useRef<HTMLElement>(null);
  const anchor = useRef<{ index: number; workerId?: string }>({ index: 0 });
  const viewport = useRef({ width: 0, count: 0 });
  const jumping = useRef(false);
  const [current, setCurrent] = useState<number | null>(null);

  // The sibling scrollport ref is attached after this child's layout phase.
  useEffect(() => {
    const port = columns.current;
    if (!port) return;
    const update = () => {
      const max = port.scrollWidth - port.clientWidth;
      if (max <= 1 || jumping.current) return;
      const first = port.children[0] as HTMLElement;
      const second = port.children[1] as HTMLElement | undefined;
      const step = Math.max(1, second ? second.offsetLeft - first.offsetLeft : first.offsetWidth);
      // Adjacent lanes can share the same clamped scroll position on tablets.
      if (Math.abs(port.scrollLeft - Math.min(max, anchor.current.index * step)) <= 1) return;
      const index = port.scrollLeft >= max - 1 ? lanes.length
        : Math.min(lanes.length, Math.max(0, Math.round(port.scrollLeft / step)));
      anchor.current = { index, workerId: lanes[index - 1]?.worker.workerId };
      setCurrent(index);
    };
    const align = () => {
      const previous = anchor.current;
      const found = previous.workerId === undefined ? 0
        : lanes.findIndex(lane => lane.worker.workerId === previous.workerId) + 1;
      const index = found || Math.min(previous.index, lanes.length);
      anchor.current = { index, workerId: lanes[index - 1]?.worker.workerId };
      if (port.scrollWidth - port.clientWidth <= 1) {
        viewport.current.width = 0;
        jumping.current = false;
        setCurrent(null);
        return;
      }
      if (index !== previous.index || viewport.current.width !== port.clientWidth || viewport.current.count !== lanes.length) {
        viewport.current = { width: port.clientWidth, count: lanes.length };
        jumping.current = false;
        const lane = port.children[index] as HTMLElement;
        port.scrollLeft = lane.offsetLeft - (port.children[0] as HTMLElement).offsetLeft;
      }
      setCurrent(index);
    };
    const settle = () => {
      jumping.current = false;
      update();
    };
    align();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(align);
    observer?.observe(port);
    port.addEventListener("scroll", update, { passive: true });
    port.addEventListener("scrollend", settle);
    return () => {
      observer?.disconnect();
      port.removeEventListener("scroll", update);
      port.removeEventListener("scrollend", settle);
    };
  }, [columns, lanes]);
  useLayoutEffect(() => {
    const bar = nav.current;
    if (!bar || current === null) return;
    const item = bar.children[current] as HTMLElement | undefined;
    if (!item) return;
    const reveal = () => {
      if (item.offsetLeft < bar.scrollLeft) bar.scrollLeft = item.offsetLeft;
      else if (item.offsetLeft + item.offsetWidth > bar.scrollLeft + bar.clientWidth) {
        bar.scrollLeft = item.offsetLeft + item.offsetWidth - bar.clientWidth;
      }
    };
    reveal();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(reveal);
    observer.observe(bar);
    return () => observer.disconnect();
  }, [current]);
  if (current === null) return null;
  function jump(index: number, keyboard: boolean, focusLane = true) {
    const port = columns.current;
    if (!port) return;
    const lane = port.children[index] as HTMLElement;
    const first = port.children[0] as HTMLElement;
    anchor.current = { index, workerId: lanes[index - 1]?.worker.workerId };
    setCurrent(index);
    const instant = keyboard || window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const left = lane.offsetLeft - first.offsetLeft;
    const target = Math.min(port.scrollWidth - port.clientWidth, left);
    // Keep the destination highlighted while intermediate lanes pass through.
    jumping.current = !instant && "onscrollend" in port && Math.abs(port.scrollLeft - target) > 1;
    port.scrollTo({ left, top: 0, behavior: instant ? "instant" : "smooth" });
    if (keyboard && focusLane) lane.focus({ preventScroll: true });
  }
  return (
    <nav aria-label="Worker lanes" className="lane-navigation" ref={nav} onKeyDown={event => {
      if (!isPlainKey(event)) return;
      const buttons = Array.from(event.currentTarget.querySelectorAll("button"));
      const index = buttons.findIndex(button => button === event.target);
      if (index < 0) return;
      const next = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: buttons.length - 1 }[event.key];
      if (next == null) return;
      event.preventDefault();
      if (!buttons[next]) return;
      buttons[next].focus({ preventScroll: true });
      jump(next, true, false);
    }}>
      <button type="button" aria-current={current === 0 || undefined} onClick={e => jump(0, !e.detail)}>
        Staging <span className="tabular">{waiting}</span>
      </button>
      {lanes.map(({ worker, claims }, index) => {
        const running = claims.filter(task => task.status === "running").length;
        const idle = claims.filter(task => task.status === "idle").length;
        const label = `${workerLabel(worker)} · ${running} running · ${idle} idle in this view`;
        return (
          <button type="button" key={worker.workerId} aria-label={label} title={label}
            aria-current={current === index + 1 || undefined} onClick={e => jump(index + 1, !e.detail)}>
            <WorkerMark id={worker.workerId} label={workerLabel(worker)} osFamily={workerOsFamily(worker)} />
            <span className="truncate">{workerLabel(worker)}</span>
            {running > 0 && <span data-status="running"><TaskStatusIcon status="running" />{running}</span>}
            {idle > 0 && <span data-status="idle"><TaskStatusIcon status="idle" />{idle}</span>}
          </button>
        );
      })}
    </nav>
  );
}
