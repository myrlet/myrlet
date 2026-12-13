import { useMemo, useRef, useState, type PointerEvent } from "react";
import type { ActivityItem } from "../../api/types";
import { activityLabel, activityPreview, logKind, reportedError } from "./activityFacts";
import { ActivityTime } from "./activity/rowParts";

// Use time when the full range is timed. Otherwise preserve source order, including untimed events.
function density(items: readonly ActivityItem[]) {
  const timed = items.every((item) => item.timestampMs != null);
  const ordered = timed ? [...items].sort((a, b) => a.timestampMs! - b.timestampMs!) : items;
  const start = ordered[0]?.timestampMs ?? 0;
  const span = (ordered.at(-1)?.timestampMs ?? start) - start;
  const slots = Math.max(1, Math.min(144, items.length));
  const bins = Array.from({ length: slots }, () => ({ count: 0, error: -1 }));
  const positions = ordered.map((item, i) => {
    const x = timed && span > 0 ? (item.timestampMs! - start) / span : i / Math.max(1, ordered.length - 1);
    const bin = bins[Math.round(x * (slots - 1))];
    bin.count++;
    if (reportedError(item)) bin.error = i;
    return x;
  });
  return { bins, positions, ordered, timed, peak: Math.max(1, ...bins.map((b) => b.count)) };
}

export function ActivitySpark({
  items,
  onJump,
}: {
  items: readonly ActivityItem[];
  onJump: (seq: number, dragging?: boolean) => void;
}) {
  const { bins, positions, ordered, timed, peak } = useMemo(() => density(items), [items]);
  const [hover, setHover] = useState<number | null>(null);
  const [cursor, setCursor] = useState(0);
  const last = useRef<number | null>(null);
  if (!items.length) return null;
  const index = Math.min(cursor, items.length - 1);
  const active = hover == null ? undefined : ordered[hover];
  const activeBin = hover == null ? -1 : Math.round(positions[hover] * (bins.length - 1));
  function point(event: PointerEvent<HTMLDivElement>, drag: boolean) {
    const rect = event.currentTarget.getBoundingClientRect();
    if (!rect.width) return;
    const x = Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width));
    const bin = bins[Math.round(x * (bins.length - 1))];
    let i = bin.error;
    if (i < 0) {
      let lo = 0,
        hi = positions.length - 1;
      while (lo < hi) {
        const mid = (lo + hi) >>> 1;
        if (positions[mid] < x) lo = mid + 1;
        else hi = mid;
      }
      i = lo && x - positions[lo - 1] < positions[lo] - x ? lo - 1 : lo;
    }
    setHover(i);
    if (event.currentTarget.hasPointerCapture(event.pointerId) && i !== last.current) {
      last.current = i;
      setCursor(i);
      onJump(ordered[i].seq, drag);
    }
  }
  return (
    <div
      className="activity-spark"
      role="slider"
      tabIndex={0}
      aria-label={timed ? "Activity density by time" : "Activity by sequence"}
      aria-valuemin={1}
      aria-valuemax={ordered.length}
      aria-valuenow={index + 1}
      aria-valuetext={`#${ordered[index].seq} ${activityLabel(ordered[index])}`}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        last.current = null;
        point(e, false);
      }}
      onPointerMove={(e) => point(e, true)}
      onPointerLeave={() => setHover(null)}
      onPointerCancel={() => setHover(null)}
      onFocus={(e) => {
        if (e.currentTarget.matches(":focus-visible")) setHover(index);
      }}
      onBlur={() => setHover(null)}
      onKeyDown={(e) => {
        const next = {
          ArrowLeft: index - 1,
          ArrowDown: index - 1,
          ArrowRight: index + 1,
          ArrowUp: index + 1,
          Home: 0,
          End: ordered.length - 1,
        }[e.key];
        if (next == null) return;
        e.preventDefault();
        const i = Math.max(0, Math.min(ordered.length - 1, next));
        setCursor(i);
        setHover(i);
        onJump(ordered[i].seq);
      }}
    >
      {bins.map((bin, i) => (
        <i
          key={i}
          data-active={activeBin === i || undefined}
          data-error={bin.error >= 0 || undefined}
          style={{ height: bin.count ? 3 + Math.round(12 * Math.sqrt(bin.count / peak)) : 0 }}
        />
      ))}
      {active && hover != null && (
        <span
          className="spark-preview"
          style={{ left: `${positions[hover] * 100}%`, transform: `translateX(-${positions[hover] * 100}%)` }}
        >
          #{active.seq} ·{" "}
          {active.timestampMs != null && (
            <>
              <ActivityTime ms={active.timestampMs} /> ·{" "}
            </>
          )}
          {logKind(active)} · {activityPreview(active)?.slice(0, 100) || activityLabel(active)}
        </span>
      )}
    </div>
  );
}
