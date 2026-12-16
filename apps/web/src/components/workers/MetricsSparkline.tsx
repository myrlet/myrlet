/**
 * Lightweight pure SVG sparkline for Worker metric series.
 *
 * Truthfulness rules:
 * - `null` values break the stroke into disjoint segments (never drawn as `0`).
 * - Reporting gaps (`gaps[i]`: nothing reported before sample `i`) break the stroke too, so a
 *   period without samples is never drawn as an interpolated slope.
 * - Measured `0` is drawn honestly on the baseline.
 * - Hover/pointer scrubbing is supplementary; primary values remain visible outside hover.
 */

import { isPlainKey } from "../../shared/ui/isPlainKey";
import { useMemo } from "react";
import { formatTimestamp } from "../../format";

export interface SparklineSeries {
  readonly id: string;
  readonly values: readonly (number | null)[];
  readonly stroke: string;
}

export interface MetricsSparklineProps {
  readonly label: string;
  readonly timestamps: readonly number[];
  readonly window: readonly [number, number];
  readonly series: readonly SparklineSeries[];
  /** `true` at index `i` when no sample was reported between samples `i - 1` and `i`. */
  readonly gaps?: readonly boolean[];
  /** Optional explicit upper bound (e.g., capacityCores or capacityBytes). */
  readonly maxBound?: number | null;
  readonly formatScale?: (value: number) => string;
  readonly activeIndex: number | null;
  readonly onHoverIndex: (index: number | null) => void;
}

const WIDTH = 240;
const HEIGHT = 42;
const PAD_X = 2;
const PAD_Y = 4;
const NO_GAPS: readonly boolean[] = [];

function plotY(value: number, scale: number) {
  return PAD_Y + (HEIGHT - PAD_Y * 2) * (1 - Math.min(1, value / scale));
}

interface Point {
  readonly x: number;
  readonly y: number;
}

function buildSegments(
  values: readonly (number | null)[],
  xs: readonly number[],
  maxVal: number,
  gaps: readonly boolean[],
): Point[][] {
  const segments: Point[][] = [];
  let current: Point[] = [];

  for (let i = 0; i < values.length; i += 1) {
    const v = values[i];
    if (gaps[i] && current.length > 0) {
      segments.push(current);
      current = [];
    }
    if (v === null || !Number.isFinite(v) || v < 0) {
      if (current.length > 0) {
        segments.push(current);
        current = [];
      }
      continue;
    }
    const y = plotY(v, maxVal);
    current.push({ x: xs[i] ?? PAD_X, y });
  }
  if (current.length > 0) {
    segments.push(current);
  }
  return segments;
}

// Reduce only the drawn path, preserving ordered extrema within each half-unit
// column. A gap starts a new segment and the cursor retains every raw value.
function pointsToPath(points: readonly Point[]): string {
  const drawn: Point[] = [];
  if (points.length > WIDTH * 4) {
    drawn.push(points[0]);
    for (let i = 0; i < points.length;) {
      const column = Math.floor(points[i].x * 2);
      let high = i;
      let low = i;
      while (i < points.length && Math.floor(points[i].x * 2) === column) {
        if (points[i].y < points[high].y) high = i;
        if (points[i].y > points[low].y) low = i;
        i++;
      }
      drawn.push(points[Math.min(low, high)]);
      if (low !== high) drawn.push(points[Math.max(low, high)]);
    }
    drawn.push(points[points.length - 1]);
  }
  return (drawn.length ? drawn : points)
    .map((pt, index) => `${index === 0 ? "M" : "L"}${pt.x.toFixed(2)},${pt.y.toFixed(1)}`).join(" ");
}

export function MetricsSparkline({
  label,
  timestamps,
  window: [minT, maxT],
  series,
  gaps = NO_GAPS,
  maxBound = null,
  formatScale,
  activeIndex,
  onHoverIndex,
}: MetricsSparklineProps) {
  const count = timestamps.length;

  const { xs, paths, hasData, scale } = useMemo(() => {
    if (count === 0) {
      return {
        xs: [] as number[],
        paths: [] as { id: string; stroke: string; segments: (Point | string)[] }[],
        hasData: false,
        scale: 0,
      };
    }
    const spanT = Math.max(1, maxT - minT);
    const plotWidth = WIDTH - PAD_X * 2;
    const computedXs = timestamps.map((t) =>
      PAD_X + Math.max(0, Math.min(1, (t - minT) / spanT)) * plotWidth,
    );

    let observedMax = 0;
    let foundAny = false;
    for (const s of series) {
      for (const v of s.values) {
        if (v !== null && Number.isFinite(v) && v >= 0) {
          foundAny = true;
          if (v > observedMax) observedMax = v;
        }
      }
    }
    const effectiveMax =
      maxBound !== null && Number.isFinite(maxBound) && maxBound > 0
        ? Math.max(maxBound, observedMax)
        : observedMax > 0
          ? observedMax
          : 1;

    const computedPaths = series.map((s) => ({
      id: s.id,
      stroke: s.stroke,
      segments: buildSegments(s.values, computedXs, effectiveMax, gaps)
        .map(points => points.length === 1 ? points[0] : pointsToPath(points)),
    }));

    return { xs: computedXs, paths: computedPaths, hasData: foundAny, scale: effectiveMax };
  }, [count, gaps, maxBound, series, timestamps, minT, maxT]);

  const handlePointerMove = (event: React.PointerEvent<SVGSVGElement>): void => {
    if (count === 0) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    const relX = ((event.clientX - rect.left) / rect.width) * WIDTH;
    let nearest = 0;
    let bestDist = Infinity;
    for (let i = 0; i < xs.length; i += 1) {
      const dist = Math.abs(xs[i]! - relX);
      if (dist < bestDist) {
        bestDist = dist;
        nearest = i;
      }
    }
    onHoverIndex(nearest);
  };

  if (!hasData) {
    return (
      <div className="worker-sparkline-empty" aria-label={`${label}: no observations in window`}>
        No observations
      </div>
    );
  }

  const activeX = activeIndex !== null && activeIndex >= 0 && activeIndex < xs.length ? xs[activeIndex]! : null;

  const position = activeIndex ?? count - 1;
  const values = series.map(({ id, values }) => {
    const value = values[position];
    const text = value == null ? "not reported" : formatScale?.(value) ?? String(value);
    return series.length > 1 ? `${id} ${text}` : text;
  });
  return (
    <div className="spark-scale">
      {formatScale && <span title="Chart upper bound">max {formatScale(scale)}</span>}
      {activeX !== null && series.map(({ id, values, stroke }) => {
        const value = values[position];
        if (value == null || !Number.isFinite(value) || value < 0) return null;
        return <i key={id} aria-hidden className="metric-point" data-series={id} style={{
          left: `${100 * activeX / WIDTH}%`, top: `${100 * plotY(value, scale) / HEIGHT}%`, background: stroke,
        }} />;
      })}
      <svg
        className="worker-sparkline"
        viewBox={`0 0 ${WIDTH} ${HEIGHT}`}
        preserveAspectRatio="none"
        role={count > 1 ? "slider" : "img"}
        tabIndex={count > 1 ? 0 : undefined}
        aria-valuemin={count > 1 ? 1 : undefined}
        aria-valuemax={count > 1 ? count : undefined}
        aria-valuenow={count > 1 ? position + 1 : undefined}
        aria-valuetext={count > 1 ? `${formatTimestamp(timestamps[position])} · ${values.join(" · ")}` : undefined}
        aria-label={gaps.includes(true) ? `${label}, with gaps where no samples were reported` : label}
        onPointerMove={handlePointerMove}
        onPointerDown={handlePointerMove}
        onPointerLeave={event => {
          if (!event.currentTarget.matches(":focus-visible")) onHoverIndex(null);
        }}
        onFocus={event => {
          if (event.currentTarget.matches(":focus-visible")) onHoverIndex(position);
        }}
        onBlur={event => {
          if (!(event.relatedTarget instanceof Element && event.relatedTarget.matches(".worker-sparkline"))) {
            onHoverIndex(null);
          }
        }}
        onKeyDown={event => {
          if (!isPlainKey(event)) return;
          const step = Math.max(1, Math.round(count / 10));
          const next = {
            ArrowLeft: position - 1, ArrowDown: position - 1, ArrowRight: position + 1, ArrowUp: position + 1,
            Home: 0, End: count - 1, PageDown: position - step, PageUp: position + step,
          }[event.key];
          if (next === undefined) return;
          event.preventDefault();
          onHoverIndex(Math.max(0, Math.min(count - 1, next)));
        }}
      >
        <line
          x1={PAD_X}
          y1={HEIGHT - PAD_Y}
          x2={WIDTH - PAD_X}
          y2={HEIGHT - PAD_Y}
          className="worker-sparkline-baseline"
        />
        {paths.map((item) =>
          item.segments.map((segment, segIdx) =>
            typeof segment !== "string" ? (
              <circle
                key={`${item.id}-${segIdx}`}
                cx={segment.x}
                cy={segment.y}
                r={1.75}
                fill={item.stroke}
              />
            ) : (
              <path
                key={`${item.id}-${segIdx}`}
                d={segment}
                fill="none"
                stroke={item.stroke}
                strokeWidth={1.5}
                strokeLinecap="round"
                strokeLinejoin="round"
                vectorEffect="non-scaling-stroke"
              />
            ),
          ),
        )}
        {activeX !== null ? (
          <line x1={activeX} y1={PAD_Y} x2={activeX} y2={HEIGHT - PAD_Y} className="worker-sparkline-cursor" />
        ) : null}
      </svg>
    </div>
  );
}
