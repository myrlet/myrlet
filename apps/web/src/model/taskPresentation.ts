/**
 * One pure Task presentation model shared by the Topology cards, the Worker
 * Slot cards, and Task Detail.
 *
 * The model is a selector, not a store: every fact is read from the wire
 * record or the loaded Snapshot. It never invents a claim, presence, Progress
 * count, or duration. A Worker that has no loaded record has unknown presence,
 * never "online"; a preferred Worker is labelled as a preference and never as
 * an assignment.
 *
 * The graph index is the one dependency lookup used by Topology, By Worker,
 * and the Overview relations: parent/child, upstream dependencies, and the
 * downstream Tasks that declare this Task as a dependency, all from the global
 * Snapshot.
 */

import type {
  CancelState,
  ExecutionCompletionPolicy,
  ExecutorKind,
  ProgressSummary,
  ProgressStep,
  TaskRoutingHints,
  SnapshotTaskSummary,
  TaskRecord,
  TaskStatus,
  WorkerRecord,
} from "../api/types";
import {
  CANCEL_STATE_LABELS,
  TASK_STATUS_META,
  formatDuration,
  formatProgressCounts,
  formatRelativeTime,
} from "../format";
import { cardFacts, outputsOf, stepPace } from "./triage";
import { shortId } from "./shortId";
import { taskDisplayTitle } from "./taskDisplay";
import { taskParentId, type TaskTreeSource } from "./taskIndex";
import { isWorkerOnline, workerLabel } from "./workerPresence";

/* --------------------------------------------------------------------- */
/* Relation graph                                                         */
/* --------------------------------------------------------------------- */

/** One Task as it appears in a relationship list (title and status only). */
export interface TaskGraphRow {
  readonly progressSummary?: ProgressSummary | null;
  readonly id: string;
  readonly title: string;
  readonly status: TaskStatus;
}

/**
 * Bidirectional index over the loaded Snapshot (plus any bounded tree rows).
 * A related Task outside the loaded set is simply absent from `byId`; callers
 * still keep its real id and state that the read was bounded.
 */
export interface TaskRelationIndex {
  readonly byId: ReadonlyMap<string, TaskGraphRow>;
  readonly childrenByParent: ReadonlyMap<string, readonly TaskGraphRow[]>;
  /** Downstream: Tasks whose declared dependencies include this id. */
  readonly dependedOnBy: ReadonlyMap<string, readonly TaskGraphRow[]>;
  /** Upstream: declared dependencies, in record order. */
  readonly dependenciesById: ReadonlyMap<string, readonly string[]>;
  readonly parentOf: ReadonlyMap<string, string | null>;
  readonly sourceOf: ReadonlyMap<string, string | null>;
  /** Tasks whose `sourceTaskId` is this id. */
  readonly sourcedBy: ReadonlyMap<string, readonly TaskGraphRow[]>;
}

export function sourceTitle(task: TaskTreeSource): string {
  return taskDisplayTitle("task" in task ? { id: task.id, title: task.task.title } : task);
}

export function sourceDependencies(task: TaskTreeSource): readonly string[] {
  return "task" in task ? task.task.dependencies : task.dependencies;
}

export function sourceSourceTaskId(task: TaskTreeSource): string | null {
  return "task" in task ? task.task.sourceTaskId : task.sourceTaskId;
}

function rowFor(task: TaskTreeSource): TaskGraphRow {
  return { id: task.id, title: sourceTitle(task), status: task.status, progressSummary: progressSummaryOf(task) };
}

/**
 * Index the loaded Task set both ways. `relatedRows` are bounded one-hop rows
 * that carry no parent or dependency fields; they only fill in display titles.
 */
export function buildTaskRelationIndex(
  tasks: readonly TaskTreeSource[],
  relatedRows: readonly { readonly id: string; readonly title: string; readonly status: TaskStatus }[] = [],
): TaskRelationIndex {
  const byId = new Map<string, TaskGraphRow>();
  const childrenByParent = new Map<string, TaskGraphRow[]>();
  const dependedOnBy = new Map<string, TaskGraphRow[]>();
  const dependenciesById = new Map<string, readonly string[]>();
  const parentOf = new Map<string, string | null>();
  const sourceOf = new Map<string, string | null>();
  const sourcedBy = new Map<string, TaskGraphRow[]>();

  const addRow = (row: TaskGraphRow): TaskGraphRow => {
    const existing = byId.get(row.id);
    if (existing !== undefined) {
      return existing;
    }
    byId.set(row.id, row);
    return row;
  };

  for (const task of tasks) {
    const row = addRow(rowFor(task));
    const parentId = taskParentId(task);
    parentOf.set(task.id, parentId);
    if (parentId !== null && parentId !== task.id) {
      const siblings = childrenByParent.get(parentId) ?? [];
      siblings.push(row);
      childrenByParent.set(parentId, siblings);
    }
    const dependencies = sourceDependencies(task);
    dependenciesById.set(task.id, dependencies);
    for (const dependencyId of dependencies) {
      const dependents = dependedOnBy.get(dependencyId) ?? [];
      dependents.push(row);
      dependedOnBy.set(dependencyId, dependents);
    }
    const sourceId = sourceSourceTaskId(task);
    sourceOf.set(task.id, sourceId);
    if (sourceId !== null && sourceId !== task.id) {
      const retries = sourcedBy.get(sourceId) ?? [];
      retries.push(row);
      sourcedBy.set(sourceId, retries);
    }
  }

  for (const related of relatedRows) {
    addRow({ id: related.id, title: taskDisplayTitle(related), status: related.status });
  }

  return { byId, childrenByParent, dependedOnBy, dependenciesById, parentOf, sourceOf, sourcedBy };
}

/**
 * The selected Task plus every Task it is directly related to in either
 * direction: parent, children, upstream dependencies, downstream dependents,
 * and source/retry provenance. Selection focus is a one-hop fact, never a
 * transitive graph walk.
 */
export function relatedTaskIds(index: TaskRelationIndex, selectedTaskId: string | null): ReadonlySet<string> {
  if (selectedTaskId === null) return new Set();
  const related = new Set<string>([selectedTaskId]);
  const addRows = (rows: readonly TaskGraphRow[] | undefined): void => {
    for (const row of rows ?? []) related.add(row.id);
  };
  const parentId = index.parentOf.get(selectedTaskId) ?? null;
  if (parentId !== null) related.add(parentId);
  for (const dependencyId of index.dependenciesById.get(selectedTaskId) ?? []) {
    related.add(dependencyId);
  }
  const sourceId = index.sourceOf.get(selectedTaskId) ?? null;
  if (sourceId !== null) related.add(sourceId);
  addRows(index.childrenByParent.get(selectedTaskId));
  addRows(index.dependedOnBy.get(selectedTaskId));
  addRows(index.sourcedBy.get(selectedTaskId));
  return related;
}

/* --------------------------------------------------------------------- */
/* Worker eligibility                                                     */
/* --------------------------------------------------------------------- */

/**
 * A Worker can satisfy a hard capability requirement only while it is online,
 * approved, not revoked, reports every required name, and reports no unknown
 * name. A missing inventory satisfies nothing (zero facts are not a match).
 */
export function workerMeetsCapabilities(worker: WorkerRecord, required: readonly string[]): boolean {
  if (!isWorkerOnline(worker)) return false;
  const reported = worker.inventory?.capabilities ?? [];
  const unknown = new Set(worker.unknownCapabilities);
  return required.every((capability) => reported.includes(capability) && !unknown.has(capability));
}

export function hasEligibleWorker(workers: readonly WorkerRecord[], required: readonly string[]): boolean {
  return required.length > 0 && workers.some((worker) => workerMeetsCapabilities(worker, required));
}

/**
 * True only when every eligible Worker reports a known capacity and none has a
 * free Slot. One unknown inventory means "unknown", never "full".
 */
function allEligibleSlotsFull(workers: readonly WorkerRecord[]): boolean {
  if (workers.length === 0) return false;
  return workers.every((worker) => {
    const slots = worker.inventory?.slots;
    if (slots === undefined) return false;
    return slots === 0 || worker.activeTasks >= slots;
  });
}

/* --------------------------------------------------------------------- */
/* Signal                                                                 */
/* --------------------------------------------------------------------- */

export type TaskSignalTone =
  | "checking"
  | "missing-capability"
  | "blocked"
  | "slot"
  | "worker"
  | "draft"
  | "progress"
  | "missing-progress"
  | "finished"
  | "cancel";

export const SIGNAL_PRIORITY: Readonly<Record<TaskSignalTone, number>> = {
  checking: 3,
  "missing-capability": 0,
  blocked: 1,
  slot: 2,
  worker: 3,
  draft: 4,
  progress: 5,
  "missing-progress": 6,
  finished: 7,
  cancel: 8,
};

export interface TaskSignal {
  readonly text: string;
  readonly ariaText: string;
  readonly tone: TaskSignalTone;
  /** Lower wins when a surface can show only one signal. */
  readonly priority: number;
  readonly summary: ProgressSummary | null;
  /** Compact facts for the archive capsule; never a title or a verbatim dump. */
  readonly tokens: readonly string[];
}

/** Elapsed time only from a recorded end stamp; `updatedAtMs` keeps moving. */
export function recordedElapsed(task: TaskTreeSource): string | null {
  const finishedAtMs = task.finishedAtMs;
  if (finishedAtMs === null || !Number.isFinite(task.createdAtMs) || !Number.isFinite(finishedAtMs)) {
    return null;
  }
  return formatDuration(task.createdAtMs, finishedAtMs);
}

export function cancelAnswer(cancelState: CancelState | null): string {
  return cancelState === null ? "Cancellation answer not recorded" : CANCEL_STATE_LABELS[cancelState];
}

function simpleSignal(
  text: string,
  ariaText: string,
  tone: TaskSignalTone,
  tokens: readonly string[] = [text],
): TaskSignal {
  return {
    text,
    ariaText,
    tone,
    priority: SIGNAL_PRIORITY[tone],
    summary: null,
    tokens,
  };
}

export function progressSummaryOf(task: TaskTreeSource): ProgressSummary | null {
  if ("progressSummary" in task) return task.progressSummary;
  if (!task.progress) return null;
  const totalSteps = task.progress.length;
  const resolvedSteps = task.progress.filter((step) => step.status === "done" || step.status === "skipped").length;
  return { totalSteps, resolvedSteps, percentage: totalSteps ? Math.round((100 * resolvedSteps) / totalSteps) : null };
}

function routingOf(task: TaskTreeSource) {
  return "task" in task ? task.task.routing : null;
}

/** Requirements must coexist on one eligible Worker, even if their union covers all names. */
export function matchCapabilities(workers: readonly WorkerRecord[], required: readonly string[]) {
  const online = workers.filter(isWorkerOnline);
  const eligible = online.filter((worker) => workerMeetsCapabilities(worker, required));
  const missing = required.filter((cap) => !online.some((worker) => workerMeetsCapabilities(worker, [cap])));
  return { eligible, missing };
}

function buildSignal(
  task: TaskTreeSource,
  workers: readonly WorkerRecord[],
  required: readonly string[],
  completionPolicy: ExecutionCompletionPolicy | undefined,
): TaskSignal {
  const match = task.status === "queued" || task.status === "held" ? matchCapabilities(workers, required) : null;
  const blockedFirst = task.status === "held" && task.blockedBy.length > 0;
  if (!blockedFirst && match && required.length && workers.length && !match.eligible.length) {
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
        return simpleSignal("Claimed · no progress reported", "Claimed, no progress reported", "missing-progress", [
          "Claimed",
          "no progress reported",
        ]);
      }
      const text = `${formatProgressCounts(summary)} steps`;
      return {
        text,
        ariaText: `Reported progress ${text}`,
        tone: "progress",
        priority: SIGNAL_PRIORITY.progress,
        summary,
        tokens: [text],
      };
    }

    case "finished": {
      const summary = progressSummaryOf(task);
      const stepsText = summary !== null && summary.totalSteps > 0 ? `${formatProgressCounts(summary)} steps` : null;
      const elapsed = recordedElapsed(task);
      const tokens = [stepsText, elapsed].filter((part): part is string => Boolean(part));
      if (tokens.length === 0) {
        return simpleSignal("End time not recorded", "End time not recorded", "finished");
      }
      const text = tokens.join(" · ");
      return simpleSignal(text, text, "finished", tokens);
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
        priority: SIGNAL_PRIORITY.cancel,
        summary: null,
        tokens,
      };
    }
  }
}

/* --------------------------------------------------------------------- */
/* Worker presentation                                                    */
/* --------------------------------------------------------------------- */

export type TaskWorkerKind = "assigned" | "preferred" | "unclaimed";

export interface TaskWorkerPresentation {
  readonly kind: TaskWorkerKind;
  readonly workerId: string | null;
  readonly label: string;
  /** `null` when no Worker record is loaded; never optimistically `true`. */
  readonly online: boolean | null;
  readonly slotId: string | null;
  /** Tooltip: states the claim, presence, and Slot truthfully. */
  readonly title: string;
}

function workerPresentation(
  task: TaskTreeSource,
  workerById: ReadonlyMap<string, WorkerRecord>,
  onlineByWorkerId: ReadonlyMap<string, boolean> | undefined,
  preferredWorkerId: string | null,
): TaskWorkerPresentation {
  const claimedWorkerId = task.claimedWorkerId;
  const slotId = task.slotId;

  if (claimedWorkerId !== null) {
    const record = workerById.get(claimedWorkerId);
    const online = onlineByWorkerId?.get(claimedWorkerId) ?? (record === undefined ? null : isWorkerOnline(record));
    const label = record === undefined ? shortId(claimedWorkerId) : workerLabel(record);
    const status = online === null ? "presence unknown" : online ? "online" : "offline";
    return {
      kind: "assigned",
      workerId: claimedWorkerId,
      label,
      online,
      slotId,
      title: `Worker ${label} — ${status}${slotId === null ? "" : ` · ${slotId}`}`,
    };
  }

  if (preferredWorkerId !== null) {
    const record = workerById.get(preferredWorkerId);
    const online = onlineByWorkerId?.get(preferredWorkerId) ?? (record === undefined ? null : isWorkerOnline(record));
    const label = record === undefined ? shortId(preferredWorkerId) : workerLabel(record);
    return {
      kind: "preferred",
      workerId: preferredWorkerId,
      label,
      online,
      slotId: null,
      title: `Preferred Worker ${label} — not assigned`,
    };
  }

  return {
    kind: "unclaimed",
    workerId: null,
    label: "Unclaimed",
    online: null,
    slotId,
    title:
      task.status === "draft"
        ? "Captured draft; trigger it to release it for execution"
        : "No Worker has claimed this Task",
  };
}

/* --------------------------------------------------------------------- */
/* Progress presentation                                                  */
/* --------------------------------------------------------------------- */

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

export function progressPresentation(
  summary: ProgressSummary | null,
  status: TaskStatus,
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

/* --------------------------------------------------------------------- */
/* Selector                                                               */
/* --------------------------------------------------------------------- */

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
  /** Presence may be fresher than the loaded Worker record. */
  readonly onlineByWorkerId?: ReadonlyMap<string, boolean>;
  readonly workerById?: ReadonlyMap<string, WorkerRecord>;
  readonly nowMs?: number;
}

export interface TaskPresentation extends ReturnType<typeof outputsOf> {
  readonly promptExcerpt: string;
  readonly timeout: string | null;
  readonly tokens: number | null;
  readonly duration: string | null;
  readonly activityCount: number;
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
  readonly status: TaskStatus;
  readonly statusLabel: string;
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

export function selectTaskPresentation(task: TaskTreeSource, context: TaskPresentationContext = {}): TaskPresentation {
  const workers = context.workers ?? [];
  const workerById = context.workerById ?? new Map(workers.map((worker) => [worker.workerId, worker] as const));
  const extra = "task" in task ? cardFacts(task) : context.factsById?.get(task.id);
  const facts = extra && extra.updatedAtMs >= task.updatedAtMs ? extra : null;
  // A pending unclaimed Task can be edited, so only fresh facts carry its routing.
  // A claimed Task keeps the immutable definition's hints across progress refreshes.
  const claimed = task.claimedWorkerId !== null;
  const routing = routingOf(task) ?? facts?.routing ?? (claimed ? extra?.routing : undefined);
  const completionPolicy =
    ("task" in task ? task.task.execution?.completionPolicy : undefined) ??
    facts?.completionPolicy ??
    (claimed ? extra?.completionPolicy : undefined);
  const preferredWorkerId = routing?.preferredWorkerId ?? null;
  const routingPending =
    !routing &&
    context.factsById !== undefined &&
    (task.status === "queued" || task.status === "held" || task.status === "draft");
  const pendingText = extra === null ? "Routing unavailable" : "Checking worker availability…";
  const signal =
    task.status === "queued" && !routing && context.factsById !== undefined
      ? simpleSignal(pendingText, pendingText, "checking")
      : buildSignal(task, workers, routing?.requiredCapabilities ?? [], completionPolicy);
  const worker = workerPresentation(task, workerById, context.onlineByWorkerId, preferredWorkerId);
  const progress = progressPresentation(
    progressSummaryOf(task),
    task.status,
    "task" in task ? task.progress : facts?.progress,
  );
  const nowMs = context.nowMs ?? Date.now();
  const requiredCapabilities = routing?.requiredCapabilities ?? [];
  const missingCapabilities = requiredCapabilities.length
    ? matchCapabilities(workers, requiredCapabilities).missing
    : [];
  const activeStep =
    task.status === "dispatched" ? (facts?.progress?.find((step) => step.status === "running") ?? null) : null;
  const graph = context.graph;
  const blockers = new Map(task.blockedBy.map((row) => [row.taskId, row.status]));
  const upstreamTasks = [...new Set([...blockers.keys(), ...sourceDependencies(task)])]
    .map((id) => {
      const row = graph?.byId.get(id);
      const status = blockers.get(id) ?? row?.status;
      return status ? { id, title: row?.title ?? shortId(id), status, progressSummary: row?.progressSummary } : null;
    })
    .filter((row) => row !== null);
  return {
    resultExcerpt: facts?.resultExcerpt ?? "",
    links: facts?.links ?? [],
    imageArtifacts: facts?.imageArtifacts ?? [],
    documentArtifacts: facts?.documentArtifacts ?? [],
    totalArtifacts: facts?.totalArtifacts ?? 0,
    imageCount: facts?.imageCount ?? 0,
    promptExcerpt: facts?.promptExcerpt ?? "",
    timeout: facts?.timeout ?? null,
    tokens: facts?.tokens ?? null,
    duration:
      facts?.startedAtMs != null && facts.endedAtMs != null
        ? formatDuration(facts.startedAtMs, facts.endedAtMs)
        : recordedElapsed(task),
    activityCount: task.activityCount,
    requiredCapabilities,
    missingCapabilities,
    satisfiedCapabilities: requiredCapabilities.filter((name) => !missingCapabilities.includes(name)),
    upstreamTasks,
    downstreamTasks: graph?.dependedOnBy.get(task.id) ?? [],
    activeStep,
    ...(activeStep ? stepPace(activeStep, nowMs) : { elapsedMin: null, isOverrun: false }),
    id: task.id,
    title: sourceTitle(task),
    status: task.status,
    statusLabel: TASK_STATUS_META[task.status].label,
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

/* --------------------------------------------------------------------- */
/* Slot order                                                             */
/* --------------------------------------------------------------------- */

const slotCollator = new Intl.Collator("en", { numeric: true });

/** Numeric Slot order, tasks without a Slot last, `id` as the stable tie-break. */
export function compareSlotOrder(
  a: { readonly slotId: string | null; readonly id: string },
  b: { readonly slotId: string | null; readonly id: string },
): number {
  if ((a.slotId === null) !== (b.slotId === null)) return a.slotId === null ? 1 : -1;
  return slotCollator.compare(a.slotId ?? "", b.slotId ?? "") || a.id.localeCompare(b.id);
}

/** Snapshot helper: a card-ready presentation in one call. */
export function presentationForSnapshot(
  task: SnapshotTaskSummary,
  context: TaskPresentationContext = {},
): TaskPresentation {
  return selectTaskPresentation(task, context);
}

/** Task Detail helper; a record has routing hints but no derived summary. */
export function presentationForRecord(task: TaskRecord, context: TaskPresentationContext = {}): TaskPresentation {
  return selectTaskPresentation(task, context);
}
