/** Project task facts for cards, lists and the workbench without reading from the Hub. */
import type {
  CancelState,
  ExecutionCompletionPolicy,
  ExecutorKind,
  ProgressStep,
  TaskRoutingHints,
  TaskState,
  TaskStatus,
  WorkerRecord,
} from "../api/types";
import {
  CANCEL_STATE_LABELS,
  formatDuration,
  formatProgressCounts,
  formatRelativeTime,
  taskStateMeta,
} from "../format";
import { cardFacts, stepPace, type ClassifiedLink } from "./triage";
import { shortId } from "./shortId";
import type { TaskTreeSource } from "./taskIndex";
import { progressPresentation, progressSummaryOf, type TaskProgressPresentation } from "./taskProgress";
import { executionStatusOf, taskStateOf } from "./taskState";
import { sourceTitle, upstreamTasksOf, type TaskGraphRow, type TaskRelationIndex } from "./taskRelations";
import {
  allEligibleSlotsFull,
  matchCapabilities,
  workerPresentation,
  type TaskWorkerPresentation,
} from "./taskRouting";

type TaskSignalTone =
  | "checking"
  | "missing-capability"
  | "blocked"
  | "slot"
  | "worker"
  | "draft"
  | "progress"
  | "missing-progress"
  | "finished"
  | "cancel"
  | "group";

interface TaskSignal {
  readonly text: string;
  readonly ariaText: string;
  readonly tone: TaskSignalTone;
}

/** Elapsed time only from a recorded end stamp; `updatedAtMs` keeps moving. */
function recordedElapsed(task: TaskTreeSource): string | null {
  const finishedAtMs = task.finishedAtMs;
  if (finishedAtMs === null || !Number.isFinite(task.createdAtMs) || !Number.isFinite(finishedAtMs)) {
    return null;
  }
  return formatDuration(task.createdAtMs, finishedAtMs);
}

export function cancelAnswer(cancelState: CancelState | null): string {
  return cancelState === null ? "Cancellation answer not recorded" : CANCEL_STATE_LABELS[cancelState];
}

function simpleSignal(text: string, ariaText: string, tone: TaskSignalTone): TaskSignal {
  return { text, ariaText, tone };
}

function buildSignal(
  task: TaskTreeSource,
  match: ReturnType<typeof matchCapabilities> | null,
  required: readonly string[],
  completionPolicy: ExecutionCompletionPolicy | undefined,
): TaskSignal {
  if (task.kind === "coordination") {
    // The served state and execution counts only; never recomputed from loaded children.
    const text =
      task.status === "finished"
        ? "Every child Task ended"
        : task.status === "active"
          ? "Child work dispatched"
          : task.subtree.total === 0
            ? "No executions in this group"
            : "Waiting on child Tasks";
    return simpleSignal(text, text, "group");
  }
  const blockedFirst = task.status === "held" && task.blockedBy.length > 0;
  if (
    !blockedFirst &&
    (task.status === "queued" || task.status === "held") &&
    match &&
    required.length &&
    !match.eligible.length
  ) {
    const { missing } = match;
    const rest = missing.length > 1 ? ` +${missing.length - 1}` : "";
    const text = missing.length
      ? `Missing capability · ${missing[0]}${rest}`
      : "No Worker matches all required capabilities";
    return simpleSignal(
      text,
      `No online approved Worker reports all required capabilities: ${required.join(", ")}`,
      "missing-capability",
    );
  }

  switch (task.status) {
    case "draft":
      return simpleSignal("Not released for execution", "Draft, not released for execution", "draft");

    case "held": {
      const blocked = task.blockedBy;
      if (blocked.length === 0) {
        return simpleSignal("Waiting on prerequisites", "Waiting on prerequisites", "blocked");
      }
      const shortIds = blocked.map((entry) => shortId(entry.taskId));
      const shown = shortIds.slice(0, 2).join(", ");
      const more = shortIds.length > 2 ? ` +${shortIds.length - 2}` : "";
      const text = `Blocked by ${shown}${more}`;
      return simpleSignal(text, text, "blocked");
    }

    case "queued": {
      const eligible = match?.eligible ?? [];
      const compatible =
        completionPolicy === "manual"
          ? eligible.filter((worker) => worker.inventory?.executors.some((e) => e.kind !== "process"))
          : eligible;
      if (allEligibleSlotsFull(compatible)) {
        return simpleSignal("Waiting for a free Slot", "Waiting for a free Slot", "slot");
      }
      return simpleSignal("Waiting for a Worker to claim", "Waiting for a Worker to claim", "worker");
    }

    case "dispatched": {
      const summary = progressSummaryOf(task);
      if (summary === null || summary.totalSteps === 0) {
        return simpleSignal("Claimed · no progress reported", "Claimed, no progress reported", "missing-progress");
      }
      const text = `${formatProgressCounts(summary)} steps`;
      return {
        text,
        ariaText: `Reported progress ${text}`,
        tone: "progress",
      };
    }

    case "finished": {
      const summary = progressSummaryOf(task);
      const stepsText =
        summary !== null && summary.totalSteps > 0 ? `${formatProgressCounts(summary)} steps` : null;
      const elapsed = recordedElapsed(task);
      const tokens = [stepsText, elapsed].filter((part): part is string => Boolean(part));
      if (tokens.length === 0) {
        return simpleSignal("End time not recorded", "End time not recorded", "finished");
      }
      const text = tokens.join(" · ");
      return simpleSignal(text, text, "finished");
    }

    case "cancelled": {
      const elapsed = recordedElapsed(task);
      const answer = cancelAnswer(task.cancelState);
      const noteworthy =
        task.cancelState === "uncertain" || task.cancelState === "failed" || task.cancelState === "unsupported";
      const tokens = [noteworthy && task.cancelState !== "uncertain" ? answer : null, elapsed].filter(
        (part): part is string => Boolean(part),
      );
      const text = tokens.join(" · ");
      return {
        text,
        ariaText: elapsed ? `${answer} · ${elapsed}` : answer,
        tone: "cancel",
      };
    }
  }
}

export interface TaskPresentationContext {
  readonly graph?: TaskRelationIndex;
  readonly factsById?: ReadonlyMap<
    string,
    | (Partial<ReturnType<typeof cardFacts>> & {
        readonly updatedAtMs: number;
        readonly routing: TaskRoutingHints;
        readonly progress: readonly ProgressStep[] | null;
        readonly completionPolicy?: ExecutionCompletionPolicy;
      })
    | null
  >;
  readonly workers?: readonly WorkerRecord[];
  readonly workerById?: ReadonlyMap<string, WorkerRecord>;
  readonly nowMs?: number;
}

/** Card, list and workbench facts with the Task's served `kind` and `status` pair. */
export type TaskPresentation = TaskPresentationFields & TaskState;

interface TaskPresentationFields {
  readonly links: readonly ClassifiedLink[];
  readonly resultExcerpt: string;
  readonly imageCount: number;
  readonly totalArtifacts: number;
  readonly promptExcerpt: string;
  readonly timeout: string | null;
  readonly duration: string | null;
  readonly requiredCapabilities: readonly string[];
  readonly missingCapabilities: readonly string[];
  readonly satisfiedCapabilities: readonly string[];
  readonly upstreamTasks: readonly TaskGraphRow[];
  readonly downstreamTasks: readonly TaskGraphRow[];
  readonly activeStep: ProgressStep | null;
  readonly elapsedMin: number | null;
  readonly isOverrun: boolean;
  readonly id: string;
  readonly title: string;
  readonly statusLabel: string;
  /** The status token family the state is drawn in. */
  readonly statusTone: TaskStatus;
  readonly signal: TaskSignal;
  readonly routingPending: boolean;
  readonly worker: TaskWorkerPresentation;
  readonly progress: TaskProgressPresentation;
  readonly executorKind: ExecutorKind | null;
  readonly relativeTime: string;
  readonly nowMs: number;
  readonly updatedAtMs: number;
  readonly spaceId: string;
  readonly archived: boolean;
}

export function selectTaskPresentation(
  task: TaskTreeSource,
  context: TaskPresentationContext = {},
): TaskPresentation {
  const workers = context.workers ?? [];
  const workerById = context.workerById ?? new Map(workers.map((worker) => [worker.workerId, worker] as const));
  const extra = "task" in task ? cardFacts(task) : context.factsById?.get(task.id);
  const facts = extra && extra.updatedAtMs >= task.updatedAtMs ? extra : null;
  // A pending unclaimed Task can be edited, so only fresh facts carry its routing.
  // A claimed Task keeps the immutable definition's hints across progress refreshes.
  const claimed = task.claimedWorkerId !== null;
  const routing = facts?.routing ?? (claimed ? extra?.routing : undefined);
  const completionPolicy = facts?.completionPolicy ?? (claimed ? extra?.completionPolicy : undefined);
  const preferredWorkerId = routing?.preferredWorkerId ?? null;
  const routingPending =
    !routing &&
    context.factsById !== undefined &&
    (task.status === "queued" || task.status === "held" || task.status === "draft");
  const pendingText = extra === null ? "Routing unavailable" : "Checking worker availability…";
  const requiredCapabilities = routing?.requiredCapabilities ?? [];
  const match =
    requiredCapabilities.length || task.status === "queued"
      ? matchCapabilities(workers, requiredCapabilities)
      : null;
  const signal =
    task.status === "queued" && !routing && context.factsById !== undefined
      ? simpleSignal(pendingText, pendingText, "checking")
      : buildSignal(task, workers.length ? match : null, requiredCapabilities, completionPolicy);
  const worker = workerPresentation(task, workerById, preferredWorkerId);
  const progress = progressPresentation(
    progressSummaryOf(task),
    executionStatusOf(task),
    "task" in task ? task.progress : facts?.progress,
  );
  const nowMs = context.nowMs ?? Date.now();
  const missingCapabilities = match?.missing ?? [];
  const activeStep =
    task.status === "dispatched" ? (facts?.progress?.find((step) => step.status === "running") ?? null) : null;
  const graph = context.graph;
  const upstreamTasks = upstreamTasksOf(task, graph);
  return {
    resultExcerpt: facts?.resultExcerpt ?? "",
    links: facts?.links ?? [],
    totalArtifacts: facts?.totalArtifacts ?? 0,
    imageCount: facts?.imageCount ?? 0,
    promptExcerpt: facts?.promptExcerpt ?? "",
    timeout: facts?.timeout ?? null,
    duration:
      facts?.startedAtMs != null && facts.endedAtMs != null
        ? formatDuration(facts.startedAtMs, facts.endedAtMs)
        : recordedElapsed(task),
    requiredCapabilities,
    missingCapabilities,
    satisfiedCapabilities: requiredCapabilities.filter((name) => !missingCapabilities.includes(name)),
    upstreamTasks,
    downstreamTasks: graph?.dependedOnBy.get(task.id) ?? [],
    activeStep,
    ...(activeStep ? stepPace(activeStep, nowMs) : { elapsedMin: null, isOverrun: false }),
    id: task.id,
    title: sourceTitle(task),
    ...taskStateOf(task),
    statusLabel: taskStateMeta(task).label,
    statusTone: taskStateMeta(task).tone,
    signal,
    routingPending,
    worker,
    progress,
    executorKind: task.executorKind ?? routing?.preferredExecutorKind ?? null,
    relativeTime: formatRelativeTime(task.updatedAtMs, nowMs),
    nowMs,
    updatedAtMs: task.updatedAtMs,
    spaceId: "task" in task ? task.task.spaceId : task.spaceId,
    archived: task.archivedAtMs !== null && Number.isFinite(task.archivedAtMs),
  };
}
