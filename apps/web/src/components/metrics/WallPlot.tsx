import { useState, type PointerEvent } from "react";
import type { metricsModel } from "../../model/metricsModel";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { duration } from "./Comparison";

type Rows = ReturnType<typeof metricsModel>["wall"][number]["rows"];

/** A single keyboard stop scrubs the same sorted tasks as the pointer. */
export function WallPlot({ rows }: { rows: Rows }) {
  const [pinned, pin] = useState(0);
  const [hover, preview] = useState<number>();
  const index = Math.min(hover ?? pinned, rows.length - 1);
  const { task, queue, active, wait } = rows[index];
  const max = Math.max(...rows.map(r => r.wall));
  if (!max) return null;
  const height = (ms: number) => 120 * ms / max;
  const readout = `${task.id} · Queue ${duration(queue)} · Active ${duration(active)} · Wait ${duration(wait)}`;
  function locate(e: PointerEvent<SVGSVGElement>) {
    const rect = e.currentTarget.getBoundingClientRect();
    return Math.max(0, Math.min(rows.length - 1, Math.floor((e.clientX - rect.left) * rows.length / rect.width)));
  }
  return <section className="metrics-plot">
    <h3>Individual tasks · longest wait first</h3>
    <div>
      <svg aria-hidden width="88" height="144">
        {[max, max / 2, 0].map((v, i) => <text x="80" y={16 + i * 60} textAnchor="end" key={i}>{duration(v)}</text>)}
      </svg>
      <svg role="slider" tabIndex={0} aria-label="Individual tasks" aria-valuemin={1} aria-valuemax={rows.length}
        aria-valuenow={index + 1} aria-valuetext={readout} width="100%" height="144"
        onPointerMove={e => preview(locate(e))} onPointerLeave={() => preview(undefined)} onPointerDown={e => pin(locate(e))}
        onKeyDown={e => {
          if (!isPlainKey(e)) return;
          const steps: Record<string, number> = { ArrowLeft: index - 1, ArrowRight: index + 1, ArrowDown: index - 1,
            ArrowUp: index + 1, j: index + 1, k: index - 1, Home: 0, End: rows.length - 1 };
          if (!(e.key in steps)) return;
          e.preventDefault();
          preview(undefined);
          pin(Math.max(0, Math.min(rows.length - 1, steps[e.key])));
        }}>
        {[12, 42, 72, 102, 132].map(y => <line key={y} x2="100%" y1={y} y2={y} stroke="var(--border-subtle)" />)}
        {rows.map((r, i) => <svg key={r.task.id} x={`${i * 100 / rows.length}%`} width={`${100 / rows.length}%`} height="144">
          <rect y={132 - height(r.queue)} width="90%" height={height(r.queue)} fill="var(--status-queued-fg)" />
          <rect y={132 - height(r.queue + r.active)} width="90%" height={height(r.active)} fill="var(--metric-input)" />
          <rect y={132 - height(r.wall)} width="90%" height={height(r.wait)} fill="var(--metric-cache)" />
          {index === i && <rect y="136" width="90%" height="3" fill="currentColor" />}
        </svg>)}
      </svg>
    </div>
    <p>{readout}</p>
  </section>;
}
