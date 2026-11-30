/**
 * Pure projections over the latest accepted Progress steps.
 *
 * Full Task detail carries the ordered step array only (the report-level
 * estimate lives in the list/Snapshot `progressSummary`). Counting `done` and
 * `skipped` is the same floor rule the Hub applies; nothing here predicts
 * remaining time or infers a step time the Harness did not report.
 */

import type { ProgressStep } from "../api/types";

export interface StepCounts {
  /** Steps whose status is `done` or `skipped`, kept distinct in the list itself. */
  readonly resolvedSteps: number;
  readonly totalSteps: number;
  /** Integer floor of `100 × resolved / total`; `null` for an explicitly empty plan. */
  readonly percentage: number | null;
}

export function stepCounts(steps: readonly ProgressStep[]): StepCounts {
  const totalSteps = steps.length;
  const resolvedSteps = steps.filter(
    (step) => step.status === "done" || step.status === "skipped",
  ).length;
  const percentage =
    totalSteps > 0 ? Math.floor((100 * resolvedSteps) / totalSteps) : null;
  return { resolvedSteps, totalSteps, percentage };
}
