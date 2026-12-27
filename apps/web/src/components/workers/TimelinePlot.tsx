import { createContext, useContext, useId, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { formatCompactDateTime } from "../../format";
import { concurrency, runningAt } from "../../model/concurrency";

const Cursor = createContext<number | null>(null);

export function LaneReading({ intervals, now }: {
  intervals: readonly { start: number; end: number; state: string; round: number; point?: boolean }[];
  now: number;
}) {
  const time = useContext(Cursor);
  if (time === null) return <span className="lane-reading" aria-hidden />;
  const row = intervals.find(i => !i.point && i.state !== "Failed" && i.start <= time &&
    (time < i.end || (time === now && i.end === now && i.start < i.end)));
  return <span className="lane-reading" title="At cursor · loaded intervals only">
    {row ? `${row.state} · R${row.round}` : "—"}
  </span>;
}

/** Only the crosshair and readout change on pointer movement. The lane children stay mounted. */
export function TimelinePlot({ plot, hidden = false, partial = false, since, now, capacity, children }: {
  hidden?: boolean; partial?: boolean; plot: ReturnType<typeof concurrency>; since: number; now: number; capacity: number; children: ReactNode;
}) {
  const gradient = useId();
  const graph = useRef<SVGSVGElement>(null);
  const [pointer, setPointer] = useState<number | null>(null);
  const [keyboard, setKeyboard] = useState<number | null>(null);
  const cursor = pointer ?? keyboard;
  const { points, peak } = plot;
  if (hidden || !peak) return <div className="timeline-plot">{children}</div>;
  const ceiling = Math.max(1, capacity, peak);
  const y = (n: number) => 58 - 50 * n / ceiling;
  const path = "M0 58" + points.map(p => `H${1000 * (p.time - since) / (now - since)}V${y(p.running)}`).join("") + "H1000";
  const time = cursor == null ? null : since + (now - since) * cursor;
  const value = cursor ?? 0.5;
  const stamp = since + (now - since) * value;
  const running = runningAt(points, stamp);
  const readout = `${formatCompactDateTime(stamp, "second")} · ${running} running`;
  return <div className="timeline-plot"
    style={cursor == null ? undefined : { "--cursor-x": `${100 * cursor}%` } as CSSProperties}
    data-scrubbing={cursor != null || undefined} onPointerLeave={() => setPointer(null)}
    onPointerMove={event => {
      const bounds = graph.current?.getBoundingClientRect();
      if (!bounds?.width || event.pointerType === "touch") return;
      const x = (event.clientX - bounds.left) / bounds.width;
      setPointer(x < 0 || x > 1 ? null : x);
    }}>
    <div className="timeline-wave">
      <div className="timeline-readout" title="Running slots from loaded intervals. Dashed line shows current schedulable capacity.">
        <strong>{time == null ? `Peak ${peak} running` : readout}</strong>
        {partial && <span className="timeline-stale">Partial</span>}
        {capacity > 0 && <span>{time == null ? peak : running}/{capacity} capacity</span>}
      </div>
      <div className="timeline-scrub">
        <input type="range" min="0" max="1000" aria-label="Inspect loaded slot intervals" aria-valuetext={readout}
          value={Math.round(value * 1000)} onFocus={() => setKeyboard(value)} onBlur={() => setKeyboard(null)}
          onChange={event => { setPointer(null); setKeyboard(event.target.valueAsNumber / 1000); }} />
        <svg ref={graph} viewBox="0 0 1000 60" preserveAspectRatio="none" aria-hidden>
          <defs><linearGradient id={gradient} x1="0" x2="0" y1="0" y2="1">
            <stop stopColor="currentColor" stopOpacity=".2" /><stop offset="1" stopColor="currentColor" stopOpacity=".025" />
          </linearGradient></defs>
          {!!capacity && <line className="timeline-limit" x2="1000" y1={y(capacity)} y2={y(capacity)}
            strokeDasharray="3 4" vectorEffect="non-scaling-stroke" />}
          <path d={`${path}V58H0Z`} fill={`url(#${gradient})`} />
          <path d={path} fill="none" stroke="currentColor" vectorEffect="non-scaling-stroke" />
        </svg>
        {cursor != null && <div className="timeline-crosshair" aria-hidden><span /></div>}
      </div>
    </div>
    <Cursor.Provider value={time}>{children}</Cursor.Provider>
  </div>;
}
