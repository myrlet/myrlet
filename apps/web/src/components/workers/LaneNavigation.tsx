import { WorkerMark } from "./WorkerMark";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { workerLabel } from "../../model/workerPresence";
import { workerOsFamily } from "../../model/workerInventory";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { TaskStatusIcon } from "../StatusBadge";

/** Jump across overflowing worker sections without changing the task filter or selection. */
export function LaneNavigation({ sections, lanes, waiting }: {
  sections: RefObject<HTMLDivElement | null>;
  lanes: readonly { worker: WorkerRecord; claims: readonly SnapshotTaskSummary[] }[];
  waiting: number;
}) {
  const nav = useRef<HTMLElement>(null);
  const jumping = useRef(false);
  const [current, setCurrent] = useState<number | null>(null);
  const hasStaging = waiting > 0;
  const totalItems = (hasStaging ? 1 : 0) + lanes.length;

  useEffect(() => {
    const port = sections.current;
    if (!port) return;
    const anchors = () => Array.from(port.querySelectorAll<HTMLElement>("[data-lane-anchor]"));

    const update = () => {
      const max = port.scrollHeight - port.clientHeight;
      if (max <= 1 || totalItems <= 1) {
        jumping.current = false;
        setCurrent(null);
        return;
      }
      if (jumping.current) return;
      const list = anchors();
      if (!list.length) return;
      if (port.scrollTop >= max - 2) {
        setCurrent(list.length - 1);
        return;
      }
      const firstTop = list[0].offsetTop;
      const offset = port.scrollTop + firstTop + 24;
      let active = 0;
      for (let i = 0; i < list.length; i += 1) {
        if (list[i].offsetTop <= offset) active = i;
        else break;
      }
      setCurrent(active);
    };

    const settle = () => {
      jumping.current = false;
      update();
    };

    update();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(update);
    observer?.observe(port);
    if (port.firstElementChild) observer?.observe(port.firstElementChild);
    port.addEventListener("scroll", update, { passive: true });
    port.addEventListener("scrollend", settle);
    return () => {
      observer?.disconnect();
      port.removeEventListener("scroll", update);
      port.removeEventListener("scrollend", settle);
    };
  }, [sections, lanes, totalItems]);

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

  function jump(index: number, keyboard: boolean, focusSection = true) {
    const port = sections.current;
    if (!port) return;
    const list = Array.from(port.querySelectorAll<HTMLElement>("[data-lane-anchor]"));
    const targetEl = list[index];
    if (!targetEl) return;
    const firstTop = list[0].offsetTop;
    setCurrent(index);
    const instant = keyboard || window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const top = Math.max(0, targetEl.offsetTop - firstTop);
    const clamped = Math.min(port.scrollHeight - port.clientHeight, top);
    jumping.current = !instant && "onscrollend" in port && Math.abs(port.scrollTop - clamped) > 1;
    port.scrollTo({ top, left: 0, behavior: instant ? "instant" : "smooth" });
    if (keyboard && focusSection) targetEl.focus({ preventScroll: true });
  }

  return (
    <nav aria-label="Worker sections" className="lane-navigation" ref={nav} onKeyDown={(event) => {
      if (!isPlainKey(event)) return;
      const buttons = Array.from(event.currentTarget.querySelectorAll("button"));
      const index = buttons.findIndex((button) => button === event.target);
      if (index < 0) return;
      const next = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: buttons.length - 1 }[event.key];
      if (next == null) return;
      event.preventDefault();
      if (!buttons[next]) return;
      buttons[next].focus({ preventScroll: true });
      jump(next, true, false);
    }}>
      {hasStaging && (
        <button type="button" aria-current={current === 0 || undefined} onClick={(e) => jump(0, !e.detail)}>
          Staging <span className="tabular">{waiting}</span>
        </button>
      )}
      {lanes.map(({ worker, claims }, index) => {
        const navIndex = index + (hasStaging ? 1 : 0);
        const running = claims.filter((task) => task.status === "running").length;
        const idle = claims.filter((task) => task.status === "idle").length;
        const label = `${workerLabel(worker)} · ${running} running · ${idle} idle in this view`;
        return (
          <button
            type="button"
            key={worker.workerId}
            aria-label={label}
            title={label}
            aria-current={current === navIndex || undefined}
            onClick={(e) => jump(navIndex, !e.detail)}
          >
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
