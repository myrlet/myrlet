import type { ProgressStep } from "../../api/types";

/** The reported timestamps only; no lifecycle or elapsed-time inference. */
export function reportedStepDurationMs(
  step: Pick<ProgressStep, "startedAtMs" | "endedAtMs">,
): number | null {
  const { startedAtMs, endedAtMs } = step;
  if (
    startedAtMs == null ||
    endedAtMs == null ||
    !Number.isFinite(startedAtMs) ||
    !Number.isFinite(endedAtMs) ||
    endedAtMs < startedAtMs
  ) {
    return null;
  }
  return endedAtMs - startedAtMs;
}

export interface PlanSegment {
  readonly status: ProgressStep["status"];
  readonly index: number;
  readonly weight: number;
  readonly timed: boolean;
}

/**
 * Split a reported plan into per-row segments. A valid start/end pair uses its
 * real elapsed weight; every other row uses one unit. A zero-duration row also
 * keeps a small visible unit so a confirmed instantaneous step does not vanish.
 */
export function planSegments(steps: readonly ProgressStep[]): readonly PlanSegment[] {
  const durations = steps.map(reportedStepDurationMs);
  const total = durations.reduce<number>((sum, ms) => sum + (ms ?? 0), 0);
  const fallback = total > 0 ? Math.max(1, total / steps.length) : 1;
  return steps.map((step, i) => {
    const ms = durations[i] ?? 0;
    return { status: step.status, index: step.index, weight: ms > 0 ? ms : fallback, timed: ms > 0 };
  });
}

/** Stable percentage widths; a final remainder keeps the row exactly full. */
export function planSegmentWidths(segments: readonly PlanSegment[]): readonly number[] {
  if (segments.length === 0) return [];
  const total = segments.reduce((sum, segment) => sum + segment.weight, 0);
  const widths = segments.map((segment) => (100 * segment.weight) / total);
  const current = widths.reduce((sum, width) => sum + width, 0);
  widths[widths.length - 1] += 100 - current;
  return widths;
}
