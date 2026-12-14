/**
 * Progress presentation from the Hub's derived Round statistics.
 *
 * A Task has no stored whole-Task plan: each Round owns its latest reported
 * steps, and the Hub derives `completedSteps` / `knownSteps` across Rounds.
 * Unknown future work means there is no authoritative whole-Task percentage,
 * so this module never computes one. `knownSteps === 0` is "no reported steps",
 * not zero progress.
 */

import type { RoundStats, TaskStatus } from "../api/types";
import { isLiveStatus } from "./taskState";

export type ProgressSegmentState = "filled" | "next" | "pending";
export type TaskProgressKind = "steps" | "indeterminate" | "empty" | "none";

export interface TaskProgressPresentation {
  readonly kind: TaskProgressKind;
  readonly completedSteps: number;
  readonly knownSteps: number;
  /** The active frontier is shown only while a Round is running. */
  readonly hasActiveStep: boolean;
  readonly ariaText: string;
}

const NO_PROGRESS: TaskProgressPresentation = {
  kind: "none",
  completedSteps: 0,
  knownSteps: 0,
  hasActiveStep: false,
  ariaText: "No steps reported",
};

const EMPTY_PLAN: TaskProgressPresentation = {
  kind: "empty",
  completedSteps: 0,
  knownSteps: 0,
  hasActiveStep: false,
  ariaText: "Empty plan",
};

/**
 * `status` is the execution status; a coordination Task passes `null` and
 * reports no Progress. `rounds` is the Hub's derived statistics for the Task.
 */
export function progressPresentation(
  rounds: RoundStats | null,
  status: TaskStatus | null,
): TaskProgressPresentation {
  if (rounds === null) {
    return status !== null && isLiveStatus(status)
      ? { ...NO_PROGRESS, kind: "indeterminate", ariaText: "Claimed, no steps reported" }
      : NO_PROGRESS;
  }
  const known = Math.max(0, Math.floor(rounds.knownSteps));
  const completed = Math.min(known, Math.max(0, Math.floor(rounds.completedSteps)));
  if (known === 0) {
    return status !== null && isLiveStatus(status)
      ? { ...NO_PROGRESS, kind: "indeterminate", ariaText: "Claimed, no steps reported" }
      : EMPTY_PLAN;
  }
  return {
    kind: "steps",
    completedSteps: completed,
    knownSteps: known,
    // A Round must be running to show a frontier; `idle` and `closing` keep
    // their last reported marks static.
    hasActiveStep: status === "running",
    ariaText: `${completed} of ${known} reported steps completed`,
  };
}
