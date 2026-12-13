import type { ProgressStep, ProgressSummary, TaskStatus } from "../api/types";
import type { TaskTreeSource } from "./taskIndex";

export function progressSummaryOf(task: TaskTreeSource): ProgressSummary | null {
  if ("progressSummary" in task) return task.progressSummary;
  if (!task.progress) return null;
  const totalSteps = task.progress.length;
  const resolvedSteps = task.progress.filter((step) => step.status === "done" || step.status === "skipped").length;
  return {
    totalSteps,
    resolvedSteps,
    percentage: totalSteps ? Math.round((100 * resolvedSteps) / totalSteps) : null,
  };
}

export type ProgressSegmentState = "filled" | "next" | "pending";
export type TaskProgressKind = "steps" | "indeterminate" | "empty" | "none";

export interface TaskProgressPresentation {
  readonly kind: TaskProgressKind;
  readonly resolvedSteps: number;
  readonly totalSteps: number;
  readonly segments: readonly ProgressSegmentState[];
  /** The active frontier is shown only while the Task is dispatched. */
  readonly hasActiveStep: boolean;
  readonly ariaText: string;
}

const NO_PROGRESS: TaskProgressPresentation = {
  kind: "none",
  resolvedSteps: 0,
  totalSteps: 0,
  segments: [],
  hasActiveStep: false,
  ariaText: "No progress reported",
};

/** `status` is the execution status; a coordination Task passes `null` and reports no Progress. */
export function progressPresentation(
  summary: ProgressSummary | null,
  status: TaskStatus | null,
  steps?: readonly ProgressStep[] | null,
): TaskProgressPresentation {
  if (summary === null) {
    return status === "dispatched"
      ? {
          ...NO_PROGRESS,
          kind: "indeterminate",
          ariaText: "Claimed, no progress reported",
        }
      : NO_PROGRESS;
  }
  const total = Math.max(0, Math.floor(summary.totalSteps));
  const resolved = Math.min(total, Math.max(0, Math.floor(summary.resolvedSteps)));
  if (total === 0) {
    return {
      kind: "empty",
      resolvedSteps: 0,
      totalSteps: 0,
      segments: [],
      hasActiveStep: false,
      ariaText: "Empty plan",
    };
  }
  const segments: ProgressSegmentState[] =
    steps?.length === total
      ? steps.map((step) => {
          if (step.status === "done" || step.status === "skipped") return "filled";
          return status === "dispatched" && step.status === "running" ? "next" : "pending";
        })
      : Array.from({ length: total }, (_, i) => (i < resolved ? "filled" : "pending"));
  const activeFrontier = segments.includes("next");
  return {
    kind: "steps",
    resolvedSteps: resolved,
    totalSteps: total,
    segments,
    hasActiveStep: activeFrontier,
    ariaText: `${resolved} of ${total} steps resolved`,
  };
}
