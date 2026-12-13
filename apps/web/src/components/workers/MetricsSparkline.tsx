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

import { useMemo } from "react";

export interface SparklineSeries {
  readonly id: string;
  readonly values: readonly (number | null)[];
  readonly stroke: string;
}

export interface MetricsSparklineProps {
  readonly label: string;
  readonly timestamps: readonly number[];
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
  const plotHeight = HEIGHT - PAD_Y * 2;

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
    const ratio = maxVal > 0 ? Math.min(1, v / maxVal) : 0;
    const y = PAD_Y + plotHeight * (1 - ratio);
    current.push({ x: xs[i] ?? PAD_X, y });
  }
  if (current.length > 0) {
    segments.push(current);
  }
  return segments;
}

function pointsToPath(points: readonly Point[]): string {
  if (points.length === 0) return "";
  return points.map((pt, idx) => `${idx === 0 ? "M" : "L"}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`).join(" ");
}

export function MetricsSparkline({
  label,
  timestamps,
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
        paths: [] as { id: string; stroke: string; segments: Point[][] }[],
        hasData: false,
        scale: 0,
      };
    }
    const minT = timestamps[0]!;
    const maxT = timestamps[count - 1]!;
    const spanT = Math.max(1, maxT - minT);
    const plotWidth = WIDTH - PAD_X * 2;
    const computedXs = timestamps.map((t) =>
      count === 1 ? PAD_X + plotWidth / 2 : PAD_X + ((t - minT) / spanT) * plotWidth,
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
      segments: buildSegments(s.values, computedXs, effectiveMax, gaps),
    }));

    return { xs: computedXs, paths: computedPaths, hasData: foundAny, scale: effectiveMax };
  }, [count, gaps, maxBound, series, timestamps]);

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

  return (
    <div className="spark-scale">
      {formatScale && <span title="Chart upper bound">max {formatScale(scale)}</span>}
      <svg
        className="worker-sparkline"
        viewBox={`0 0 ${WIDTH} ${HEIGHT}`}
        preserveAspectRatio="none"
        role="img"
        aria-label={gaps.includes(true) ? `${label}, with gaps where no samples were reported` : label}
        onPointerMove={handlePointerMove}
        onPointerLeave={() => onHoverIndex(null)}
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
            segment.length === 1 ? (
              <circle
                key={`${item.id}-${segIdx}`}
                cx={segment[0]!.x}
                cy={segment[0]!.y}
                r={1.75}
                fill={item.stroke}
              />
            ) : (
              <path
                key={`${item.id}-${segIdx}`}
                d={pointsToPath(segment)}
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
