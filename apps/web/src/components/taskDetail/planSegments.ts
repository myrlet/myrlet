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

/** Only a positive integral minute value is a usable Harness estimate. */
export function hasStepEstimate(
  step: Pick<ProgressStep, "estimateMin">,
): boolean {
  return Number.isSafeInteger(step.estimateMin) && step.estimateMin >= 1;
}

/**
 * Step pace from its own reported start and estimate. Only a running, estimated
 * step with a reported start is measurable; nothing is inferred from absence.
 */
export function stepPace(
  step: Pick<ProgressStep, "status" | "startedAtMs" | "endedAtMs" | "estimateMin">,
  nowMs: number,
): { elapsedMin: number | null; isOverrun: boolean } {
  if (step.status !== "running" || step.startedAtMs == null) {
    return { elapsedMin: null, isOverrun: false };
  }
  const end = step.endedAtMs ?? nowMs;
  const elapsedMin = Math.max(0, Math.floor((end - step.startedAtMs) / 60_000));
  return {
    elapsedMin,
    isOverrun: hasStepEstimate(step) && elapsedMin > step.estimateMin,
  };
}
