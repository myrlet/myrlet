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
export function hasStepEstimate(step: ProgressStep): boolean {
  return Number.isSafeInteger(step.estimateMin) && step.estimateMin >= 1;
}
