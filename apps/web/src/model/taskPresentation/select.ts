/**
 * Task presentation selector: joins routing, Worker assignment, progress,
 * blockers and cached card facts into the projection every surface reads.
 */

import type {
  ExecutionCompletionPolicy,
  ExecutorKind,
  RoundStats,
  TaskPriority,
  TaskRoutingHints,
  TaskStatus,
  WorkerRecord,
} from "../../api/types";
import { formatDuration, formatRelativeTime, taskStateMeta } from "../../format";
import { cardFacts, cardRoundNumber, type CardRound, type ClassifiedLink } from "../triage";
import { workerLabel } from "../workerPresence";
import type { TaskTreeSource } from "../taskIndex";
import { progressPresentation, type TaskProgressPresentation } from "../taskProgress";
import { currentRound, formatActiveTime, formatElapsed, roundStateFacts, type RoundStateFacts } from "../taskRounds";
import { blockingTasksOf, sourceTitle, type DependencyRow, type TaskGraphRow, type TaskRelationIndex } from "../taskRelations";
import { matchCapabilities, workerPresentation, type TaskWorkerPresentation } from "../taskRouting";
import { buildSignal, recordedElapsed, simpleSignal, type TaskAvailability, type TaskSignal } from "./signal";

export interface TaskPresentationContext {
  readonly connected?: boolean;
  readonly graph?: TaskRelationIndex;
  readonly roundsById?: ReadonlyMap<string, CardRound>;
  readonly factsById?: ReadonlyMap<
    string,
    | (Partial<ReturnType<typeof cardFacts>> & {
        readonly updatedAtMs: number;
        readonly routing: TaskRoutingHints;
        readonly rounds: RoundStats;
        readonly completionPolicy?: ExecutionCompletionPolicy;
      })
    | null
  >;
  readonly workers?: readonly WorkerRecord[];
  readonly workerById?: ReadonlyMap<string, WorkerRecord>;
  readonly nowMs?: number;
}

/** Card, list and workbench facts with the Task's served status. */
export type TaskPresentation = TaskPresentationFields & { readonly status: TaskStatus };

interface TaskPresentationFields {
  readonly links: readonly ClassifiedLink[];
  readonly resultExcerpt: string;
  readonly resultPreview: string;
  readonly firstArtifact: string | null;
  readonly runModel: string | null;
  readonly activityCount: number;
  readonly usage: RoundStats["usage"];
  readonly imageCount: number;
  readonly totalArtifacts: number;
  readonly promptExcerpt: string;
  readonly cancelReason: string | null;
  readonly timeout: string | null;
  readonly duration: string | null;
  /** Wall-clock time since the claim, for live claims only; not active time. */
  readonly elapsed: string | null;
  /** Measured execution time across Rounds; distinct from `elapsed`. */
  readonly activeTime: string;
  readonly requiredCapabilities: readonly string[];
  readonly missingCapabilities: readonly string[];
  readonly satisfiedCapabilities: readonly string[];
  readonly blockers: readonly DependencyRow[];
  readonly downstreamTasks: readonly TaskGraphRow[];
  readonly id: string;
  readonly handle: string | null;
  readonly priority: TaskPriority;
  readonly title: string;
  readonly statusLabel: string;
  /** The status token family the state is drawn in. */
  readonly statusTone: TaskStatus;
  readonly signal: TaskSignal;
  readonly stateFacts: RoundStateFacts | null;
  readonly roundNumber: number | null;
  readonly routingPending: boolean;
  readonly worker: TaskWorkerPresentation;
  readonly progress: TaskProgressPresentation;
  readonly currentPlan: CardRound | null;
  readonly currentStep: string | null;
  readonly lastRound: CardRound | null;
  readonly blockerDetail: { worker?: string; plan?: CardRound; waitingOn?: string } | null;
  readonly observedRounds: number;
  readonly executorPreferred: boolean;
  readonly executorKind: ExecutorKind | null;
  readonly relativeTime: string;
  readonly nowMs: number;
  readonly updatedAtMs: number;
  readonly spaceId: string;
  readonly archived: boolean;
}

/**
 * The Task's connectivity/control facts. Every read projection carries the
 * Hub's served booleans; a missing control channel stays `false` rather than
 * assumed usable.
 */
function availabilityOf(task: TaskTreeSource): TaskAvailability {
  return {
    workerOnline: typeof task.workerOnline === "boolean" ? task.workerOnline : null,
    controlAvailable: typeof task.controlAvailable === "boolean" ? task.controlAvailable : null,
  };
}

/** A running upstream Task's live plan, only while it matches the Task's latest update. */
function liveUpstreamPlan(
  plan: CardRound | undefined,
  upstream: Pick<TaskGraphRow, "status" | "workerOnline" | "updatedAtMs" | "rounds">,
): CardRound | undefined {
  return upstream.status === "running" && upstream.workerOnline !== false && plan && !plan.settled &&
    plan.updatedAtMs === upstream.updatedAtMs && plan.number === upstream.rounds?.current ? plan : undefined;
}

function blockerDetailOf(
  blockers: readonly DependencyRow[],
  context: TaskPresentationContext,
  workerById: ReadonlyMap<string, WorkerRecord>,
): { worker?: string; plan?: CardRound; waitingOn?: string } | null {
  const graph = context.graph;
  const upstream = blockers.length === 1 ? graph?.byId.get(blockers[0].id) : undefined;
  if (!upstream || upstream.status !== blockers[0].status) return null;
  const upstreamWorker = upstream.claimedWorkerId ? workerById.get(upstream.claimedWorkerId) : undefined;
  const waiting = upstream.blockedBy?.length === 1 ? upstream.blockedBy[0] : undefined;
  return {
    worker: upstreamWorker ? workerLabel(upstreamWorker) : undefined,
    plan: liveUpstreamPlan(context.roundsById?.get(upstream.id), upstream),
    waitingOn: waiting ? graph?.byId.get(waiting.taskId)?.title : undefined,
  };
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
  const worker = workerPresentation(task, workerById, preferredWorkerId);
  const availability = availabilityOf(task);
  const blockers = blockingTasksOf(task, context.graph);
  const signal =
    task.status === "queued" && !routing && context.factsById !== undefined
      ? simpleSignal(pendingText, pendingText, "checking")
      : buildSignal(task, workers.length ? match : null, requiredCapabilities, completionPolicy, availability, blockers);
  const rounds = task.rounds;
  const progress = progressPresentation(rounds, task.status);
  const nowMs = context.nowMs ?? Date.now();
  const missingCapabilities = match?.missing ?? [];
  const roundNumber = currentRound(rounds);
  const plan = context.roundsById?.get(task.id);
  const currentPlan = task.status === "running" && plan && !plan.settled && plan.number === roundNumber &&
    plan.updatedAtMs === task.updatedAtMs ? plan : null;
  const graph = context.graph;
  return {
    blockerDetail: blockerDetailOf(blockers, context, workerById),
    lastRound: task.status === "idle" && plan?.settled && plan.number === cardRoundNumber(task, true) &&
      plan.updatedAtMs === task.updatedAtMs ? plan : null,
    resultExcerpt: facts?.resultExcerpt ?? "",
    resultPreview: facts?.resultPreview ?? "",
    firstArtifact: facts?.firstArtifact ?? null,
    runModel: facts?.runModel ?? null,
    activityCount: task.activityCount,
    usage: rounds.usage,
    links: facts?.links ?? [],
    totalArtifacts: facts?.totalArtifacts ?? 0,
    imageCount: facts?.imageCount ?? 0,
    promptExcerpt: facts?.promptExcerpt ?? "",
    cancelReason: facts?.cancelReason ?? null,
    timeout: facts?.timeout ?? null,
    duration:
      facts?.startedAtMs != null && facts.endedAtMs != null
        ? formatDuration(facts.startedAtMs, facts.endedAtMs)
        : recordedElapsed(task),
    elapsed: formatElapsed(task, task.status, nowMs),
    activeTime: formatActiveTime(rounds),
    requiredCapabilities,
    missingCapabilities,
    satisfiedCapabilities: requiredCapabilities.filter((name) => !missingCapabilities.includes(name)),
    blockers,
    downstreamTasks: graph?.dependedOnBy.get(task.id) ?? [],
    id: task.id,
    handle: "task" in task ? task.task.handle ?? null : task.handle ?? facts?.handle ?? null,
    priority: ("task" in task ? task.task.priority : task.priority ?? facts?.priority) ?? "normal",
    title: sourceTitle(task),
    status: task.status,
    statusLabel: taskStateMeta(task.status)?.label ?? "Unknown",
    statusTone: taskStateMeta(task.status)?.tone ?? task.status,
    signal,
    stateFacts: roundStateFacts(task, {
      workerOnline: availability.workerOnline,
      controlAvailable: availability.controlAvailable,
      roundNumber,
    }),
    roundNumber,
    routingPending,
    worker,
    progress,
    currentPlan,
    currentStep: context.connected && availability.workerOnline && worker.online && currentPlan?.focus
      ? currentPlan.focus : null,
    observedRounds: rounds.observed,
    executorPreferred: task.executorKind == null && routing?.preferredExecutorKind != null,
    executorKind: task.executorKind ?? routing?.preferredExecutorKind ?? null,
    relativeTime: formatRelativeTime(task.updatedAtMs, nowMs),
    nowMs,
    updatedAtMs: task.updatedAtMs,
    spaceId: "task" in task ? task.task.spaceId : task.spaceId,
    archived: task.archivedAtMs !== null && Number.isFinite(task.archivedAtMs),
  };
}
