import { useId, useRef, useState, type ReactNode } from "react";
import { formatCompactDateTime } from "../../format";
import { concurrency, runningAt } from "../../model/concurrency";

/** Only the crosshair and readout change on pointer movement. The lane children stay mounted. */
export function TimelinePlot({ plot, hidden = false, partial = false, since, now, capacity, children }: {
  hidden?: boolean; partial?: boolean; plot: ReturnType<typeof concurrency>; since: number; now: number; capacity: number; children: ReactNode;
}) {
  const gradient = useId();
  const graph = useRef<SVGSVGElement>(null);
  const [cursor, setCursor] = useState<number | null>(null);
  const { points, peak } = plot;
  if (hidden || !peak) return <div className="timeline-plot">{children}</div>;
  const ceiling = Math.max(1, capacity, peak);
  const y = (n: number) => 58 - 50 * n / ceiling;
  const path = "M0 58" + points.map(p => `H${1000 * (p.time - since) / (now - since)}V${y(p.running)}`).join("") + "H1000";
  const time = cursor == null ? null : since + (now - since) * cursor;
  return <div className="timeline-plot" onPointerLeave={() => setCursor(null)}
    onPointerMove={event => {
      const bounds = graph.current?.getBoundingClientRect();
      if (!bounds?.width || event.pointerType === "touch") return;
      const x = (event.clientX - bounds.left) / bounds.width;
      setCursor(x < 0 || x > 1 ? null : x);
    }}>
    <div className="timeline-wave">
      <div className="timeline-readout" title="Running slots from loaded intervals. Dashed line shows current schedulable capacity.">
        <strong>{time == null ? `Peak ${peak} running` : `${formatCompactDateTime(time, "second").slice(-8)} · ${runningAt(points, time)} running`}</strong>
        {partial && <span className="timeline-stale">Partial</span>}
        {capacity > 0 && <span>{peak}/{capacity} capacity</span>}
      </div>
      <svg ref={graph} viewBox="0 0 1000 60" preserveAspectRatio="none" aria-hidden>
        <defs><linearGradient id={gradient} x1="0" x2="0" y1="0" y2="1">
          <stop stopColor="currentColor" stopOpacity=".2" /><stop offset="1" stopColor="currentColor" stopOpacity=".025" />
        </linearGradient></defs>
        {!!capacity && <line className="timeline-limit" x2="1000" y1={y(capacity)} y2={y(capacity)}
          strokeDasharray="3 4" vectorEffect="non-scaling-stroke" />}
        <path d={`${path}V58H0Z`} fill={`url(#${gradient})`} />
        <path d={path} fill="none" stroke="currentColor" vectorEffect="non-scaling-stroke" />
      </svg>
    </div>
    {children}
    {cursor != null && <div className="timeline-crosshair" aria-hidden><i style={{ left: `${100 * cursor}%` }} /></div>}
  </div>;
}
