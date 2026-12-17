import { isPlainKey } from "../../shared/ui/isPlainKey";
import { useMemo, useRef, useState, type PointerEvent, type RefObject } from "react";
import type { ActivityItem } from "../../api/types";
import {
  activityDisplayTime,
  activityLabel,
  activityPreview,
  logKind,
  reportedError,
} from "./activityFacts";
import { useActivityViewport } from "./useActivityViewport";
import { ActivitySource, ActivityTime } from "./activity/rowParts";

// Use time when the full range is timed. Otherwise preserve source order, including untimed events.
function density(ordered: readonly ActivityItem[], width: number) {
  const times = ordered.map((item) => activityDisplayTime(item)?.ms ?? null);
  const timed = times.every(
    (ms, i): ms is number => ms != null && (!i || ms >= times[i - 1]!),
  );
  const start = times[0] ?? 0;
  const span = (times.at(-1) ?? start) - start;
  const slots = Math.max(1, Math.min(144, width ? Math.floor(width / 4) : 144, ordered.length));
  const bins = Array.from({ length: slots }, () => ({ count: 0, error: -1, message: -1 }));
  const positions = ordered.map((item, i) => {
    const x = timed && span > 0 ? (times[i]! - start) / span : i / Math.max(1, ordered.length - 1);
    const bin = bins[Math.round(x * (slots - 1))];
    // Without timestamps, equal-sized sequence buckets have no time density.
    // Measure substantive events and leave lifecycle boundaries on the baseline.
    if (timed || item.kind !== "lifecycle") bin.count++;
    if (reportedError(item)) bin.error = i;
    if (item.kind === "message") bin.message = i;
    return x;
  });
  return { bins, positions, ordered, timed, peak: Math.max(1, ...bins.map((b) => b.count)) };
}

export function ActivitySpark({
  items,
  listRef,
  onJump,
  showSources,
}: {
  items: readonly ActivityItem[];
  showSources: boolean;
  listRef: RefObject<HTMLUListElement | null>;
  onJump: (seq: number, dragging?: boolean) => void;
}) {
  const indices = useMemo(() => new Map(items.map((item, i) => [item.seq, i])), [items]);
  const view = useActivityViewport(listRef, indices);
  const { bins, positions, ordered, timed, peak } = useMemo(() => density(items, view.width), [items, view.width]);
  // Keyboard inspection follows the slider through scrolling and page loads.
  // A pointer can preview another event without moving the reading position.
  const [preview, setPreview] = useState<"keyboard" | number | null>(null);
  const [cursor, setCursor] = useState<number | null>(null);
  const last = useRef<number | null>(null);
  if (!items.length) return null;
  const lastIndex = items.length - 1;
  const first = Math.min(view.first, lastIndex);
  const end = Math.min(view.last, lastIndex);
  const visibleIndex = end === lastIndex && first > 0 ? end : first;
  const targeted = cursor == null ? undefined : indices.get(cursor);
  const index = targeted !== undefined && (!view.width || (targeted >= first && targeted <= end))
    ? targeted : visibleIndex;
  const source = ordered[index].roundNumber;
  const hover = preview === "keyboard" ? index : preview == null ? null : indices.get(preview);
  const active = hover == null ? undefined : ordered[hover];
  const current = ordered[index];
  const currentPreview = activityPreview(current)?.slice(0, 100) ?? null;
  const currentValueText = `#${current.seq} ${activityLabel(current)}${
    currentPreview == null ? "" : ` · ${currentPreview}`
  }`;
  const activeBin = hover == null ? -1 : Math.round(positions[hover] * (bins.length - 1));
  function point(event: PointerEvent<HTMLDivElement>, drag: boolean) {
    const rect = event.currentTarget.getBoundingClientRect();
    if (!rect.width) return;
    const x = Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width));
    const bin = bins[Math.round(x * (bins.length - 1))];
    let i = bin.error >= 0 ? bin.error : bin.message;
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
    setPreview(ordered[i].seq);
    if (event.currentTarget.hasPointerCapture(event.pointerId) && i !== last.current) {
      last.current = i;
      setCursor(ordered[i].seq);
      onJump(ordered[i].seq, drag);
    }
  }
  return (
    <div
      ref={view.strip}
      className="activity-spark"
      data-sources={showSources || undefined}
      role="slider"
      tabIndex={0}
      aria-label={timed ? "Activity density by time" : "Activity by sequence"}
      aria-description={`${timed ? "Events by time" : "Non-lifecycle events by sequence"}. Highlighted marks indicate messages and errors. Use arrow keys to inspect events.`}
      aria-valuemin={1}
      aria-valuemax={ordered.length}
      aria-valuenow={index + 1}
      aria-valuetext={`${source == null ? "" : `Round ${source} · `}${currentValueText}`}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        last.current = null;
        point(e, false);
      }}
      onPointerMove={(e) => point(e, true)}
      onPointerLeave={() => setPreview(null)}
      onPointerCancel={() => setPreview(null)}
      onFocus={(e) => {
        if (e.currentTarget.matches(":focus-visible")) setPreview("keyboard");
      }}
      onBlur={() => { setPreview(null); setCursor(null); }}
      onKeyDown={(e) => {
        if (!isPlainKey(e)) return;
        if (e.key === "Escape" && active) {
          e.preventDefault();
          e.stopPropagation();
          setPreview(null);
          return;
        }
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
        setCursor(ordered[i].seq);
        setPreview("keyboard");
        onJump(ordered[i].seq, true);
      }}
    >
      {showSources && view.width > 0 && <ActivitySource round={ordered[first].roundNumber} />}
      {bins.map((bin, i) => (
        <i
          key={i}
          data-active={activeBin === i || undefined}
          data-error={bin.error >= 0 || undefined}
          data-message={bin.message >= 0 || undefined}
          style={{ height: timed && !bin.count ? 0 : 3 + Math.round(13 * bin.count / peak) }}
        />
      ))}
      {view.width > 0 && (first > 0 || end < lastIndex) && (
        <span aria-hidden className="spark-window" style={{
          left: `min(calc(100% - 4px), ${positions[first] * 100}%)`,
          right: `${(1 - positions[end]) * 100}%`,
        }} />
      )}
      {active && hover != null && (() => {
        const activeTime = activityDisplayTime(active);
        return (
        <span
          className="spark-preview"
          data-above={hover <= first + 1 || undefined}
          style={{ left: `${positions[hover] * 100}%`, transform: `translateX(-${positions[hover] * 100}%)` }}
        >
          {active.roundNumber != null && `Round ${active.roundNumber} · `}#{active.seq} ·{" "}
          {activeTime != null && (
            <>
              <ActivityTime ms={activeTime.ms} timeSource={activeTime.source} /> ·{" "}
            </>
          )}
          {logKind(active)} · {activityPreview(active)?.slice(0, 100) || activityLabel(active)}
        </span>
        );
      })()}
    </div>
  );
}
