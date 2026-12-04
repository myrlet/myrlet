/**
 * The one supplemental Progress meter.
 *
 * It is a linear track whose fill is derived only from the Hub's canonical
 * `progressSummary`. The resolved share is the reported percentage, or a safe
 * `resolvedSteps / totalSteps` when the percentage is absent. An empty plan
 * (`0/0` with no percentage) stays an empty, visible track — never a full bar,
 * never a hidden one — and every unknown, zero, or negative value clamps to a
 * valid `0%`–`100%` width. The meter never infers a current or active step; it
 * carries no step identity and no visible text. The surrounding surfaces own
 * the counts and ETA labels, and this bar stays their supplemental visual.
 */

import type { CSSProperties } from "react";

import type { ProgressSummary } from "../api/types";
import "../styles/ProgressMeter.css";

export interface ProgressMeterProps {
  /** The Hub's derived summary; absent or unusable input renders an empty track. */
  readonly summary: ProgressSummary | null | undefined;
  /** Accessible name, since the meter carries no visible label. */
  readonly label?: string;
  /** Optional surface class; only spacing is adjusted per surface. */
  readonly className?: string;
}

function finite(value: number | null | undefined): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/**
 * The resolved share of the plan as a width percentage, clamped so a malformed
 * summary can never produce an invalid CSS width.
 */
function resolvedPercent(summary: ProgressSummary | null | undefined): number {
  const percentage = finite(summary?.percentage);
  if (percentage !== null) {
    return Math.min(100, Math.max(0, percentage));
  }
  const resolved = finite(summary?.resolvedSteps);
  const total = finite(summary?.totalSteps);
  if (resolved === null || total === null || total <= 0) {
    return 0;
  }
  return Math.min(100, Math.max(0, (resolved / total) * 100));
}

/** A safe, non-negative count for the ARIA value attributes. */
function safeCount(value: number | null, max: number | null): number {
  if (value === null || value < 0) {
    return 0;
  }
  const whole = Math.floor(value);
  return max === null ? whole : Math.min(max, whole);
}

export function ProgressMeter({ summary, label = "Progress", className }: ProgressMeterProps) {
  const percent = resolvedPercent(summary);
  const rawTotal = finite(summary?.totalSteps);
  const total = rawTotal === null || rawTotal <= 0 ? 0 : Math.floor(rawTotal);
  const resolved = safeCount(finite(summary?.resolvedSteps), rawTotal === null ? null : total);
  const valueText =
    summary == null || rawTotal === null || rawTotal < 0
      ? "Progress unknown"
      : rawTotal === 0
        ? "Empty plan"
        : `${resolved} of ${total} steps resolved, ${Math.round(percent)}%`;
  /* The fill width travels as a custom property so CSS owns the drawing and the
     surrounding surfaces can stay pure layout. */
  const style = { "--progress-value": `${percent}%` } as CSSProperties;

  return (
    <div
      className={className === undefined ? "progress-meter" : `progress-meter ${className}`}
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={total}
      aria-valuenow={resolved}
      aria-valuetext={valueText}
      style={style}
    >
      <span className="progress-meter-fill" />
    </div>
  );
}
