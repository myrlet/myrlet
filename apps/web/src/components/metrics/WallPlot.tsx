import { useState, type PointerEvent } from "react";
import type { metricsModel } from "../../model/metricsModel";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { formatCount } from "../../format";
import { duration } from "./Comparison";

type Rows = ReturnType<typeof metricsModel>["wall"][number]["rows"];

/** A single keyboard stop scrubs the same sorted tasks as the pointer. */
export function WallPlot({ rows }: { rows: Rows }) {
  const [pinned, pin] = useState<string>();
  const [hover, preview] = useState<number>();
  const cursor = Math.max(0, rows.findIndex(r => r.task.id === pinned));
  const index = Math.min(hover ?? cursor, rows.length - 1);
  const { task, queue, active, wait } = rows[index];
  const max = Math.max(...rows.map(r => r.wall));
  if (!max) return null;
  const height = (ms: number) => 120 * ms / max;
  const readings = [task.id, `Queue ${duration(queue)}`, `Active ${duration(active)}`, `Wait ${duration(wait)}`];
  const ariaReadings = [task.id, `Queue ${formatCount(queue)} ms`, `Active ${formatCount(active)} ms`, `Wait ${formatCount(wait)} ms`];
  function locate(e: PointerEvent<SVGSVGElement>) {
    const rect = e.currentTarget.getBoundingClientRect();
    return Math.max(0, Math.min(rows.length - 1, Math.floor((e.clientX - rect.left) * rows.length / rect.width)));
  }
  return <section className="metrics-plot">
    <h3>Individual tasks · longest wait first</h3>
    <div>
      <svg aria-hidden width="88" height="144">
        {[max, max / 2, 0].map((v, i) => i === 1 && max === 1 ? null :
          <text x="80" y={16 + i * 60} textAnchor="end" key={i}>{duration(v)}</text>)}
      </svg>
      <svg role="slider" tabIndex={0} aria-label="Individual tasks" aria-valuemin={1} aria-valuemax={rows.length}
        aria-valuenow={index + 1} aria-valuetext={ariaReadings.join(" · ")} width="100%" height="144" overflow="visible"
        onPointerMove={e => preview(locate(e))} onPointerLeave={() => preview(undefined)}
        onPointerDown={e => { preview(undefined); pin(rows[locate(e)].task.id); }}
        onFocus={() => preview(undefined)}
        onKeyDown={e => {
          if (!isPlainKey(e)) return;
          const steps: Record<string, number> = { ArrowLeft: cursor - 1, ArrowRight: cursor + 1, ArrowDown: cursor - 1,
            ArrowUp: cursor + 1, j: cursor + 1, k: cursor - 1, Home: 0, End: rows.length - 1 };
          if (!(e.key in steps)) return;
          e.preventDefault();
          preview(undefined);
          pin(rows[Math.max(0, Math.min(rows.length - 1, steps[e.key]))].task.id);
        }}>
        {[12, 42, 72, 102, 132].map(y => <line key={y} x2="100%" y1={y} y2={y} stroke="var(--border-subtle)" />)}
        {rows.map((r, i) => <svg key={r.task.id} x={`${i * 100 / rows.length}%`} width={`${100 / rows.length}%`}
          height="144" shapeRendering="crispEdges" overflow="visible">
          <rect y={132 - height(r.queue)} width="90%" height={height(r.queue)} fill="var(--status-queued-fg)" />
          <rect y={132 - height(r.queue + r.active)} width="90%" height={height(r.active)} fill="var(--metric-input)" />
          <rect y={132 - height(r.wall)} width="90%" height={height(r.wait)} fill="var(--metric-cache)" />
          {height(r.queue) > 1 && r.active + r.wait > 0 && <rect y={132 - height(r.queue)} width="90%" height="1" fill="var(--bg-surface)" />}
          {height(r.active) > 1 && r.wait > 0 && <rect y={132 - height(r.queue + r.active)} width="90%" height="1" fill="var(--bg-surface)" />}
        </svg>)}
        {/* Keep the cursor legible even when a task is only one pixel wide. */}
        <path d="M0 135 5 142H-5Z" fill="currentColor" style={{ transform: `translateX(${100 * (index + .45) / rows.length}%)` }} />
      </svg>
    </div>
    <p className="flex flex-wrap gap-x-3 gap-y-1">{readings.map((text, i) => <span key={i}>{text}</span>)}</p>
  </section>;
}
