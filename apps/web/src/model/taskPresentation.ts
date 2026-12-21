/** Project task facts for cards, lists and the workbench without reading from the Hub. */
import type {
  CancelState,
  ExecutionCompletionPolicy,
  ExecutorKind,
  RoundStats,
  TaskPriority,
  TaskRoutingHints,
  TaskState,
  TaskStatus,
  WorkerRecord,
} from "../api/types";
import {
  CANCEL_STATE_LABELS,
  DEPENDENCY_LABELS,
  formatDuration,
  formatRoundStepCounts,
  formatRelativeTime,
  taskStateMeta,
} from "../format";
import { cardFacts, cardRoundNumber, type CardRound, type ClassifiedLink } from "./triage";
import { workerLabel } from "./workerPresence";
import { shortId } from "./shortId";
import type { TaskTreeSource } from "./taskIndex";
import { progressPresentation, type TaskProgressPresentation } from "./taskProgress";
import { executionStatusOf, taskStateOf } from "./taskState";
import {
  currentRound,
  formatActiveTime,
  formatElapsed,
  roundStateFacts,
  type RoundStateFacts,
} from "./taskRounds";
import { blockingTasksOf, sourceTitle, type DependencyRow, type TaskGraphRow, type TaskRelationIndex } from "./taskRelations";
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
  | "idle"
  | "closing"
  | "stale"
  | "finished"
  | "failed"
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

/** Per-Task connectivity facts the Hub reported; `null` means not reported. */
export interface TaskAvailability {
  readonly workerOnline: boolean | null;
  readonly controlAvailable: boolean | null;
}

function buildSignal(
  task: TaskTreeSource,
  match: ReturnType<typeof matchCapabilities> | null,
  required: readonly string[],
  completionPolicy: ExecutionCompletionPolicy | undefined,
  availability: TaskAvailability,
  blockers: readonly DependencyRow[],
): TaskSignal {
  if (task.kind === "coordination") {
    // The served state and execution counts only; never recomputed from loaded children.
    const text =
      task.status === "finished"
        ? "Every child Task ended"
        : task.status === "active"
          ? "Active child tasks"
          : task.subtree.total === 0
            ? "No executions in this group"
            : "Waiting on child Tasks";
    return simpleSignal(text, text, "group");
  }
  const blockedFirst = task.status === "held" && blockers.length > 0;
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
      return simpleSignal("Manual trigger", "Manual trigger", "draft");

    case "held": {
      if (!blockers.length) {
        return simpleSignal("Waiting on prerequisites", "Waiting on prerequisites", "blocked");
      }
      const first = blockers[0];
      const text = blockers.length === 1
        ? `Blocked by ${first.title === shortId(first.id) ? "1 task" : first.title}`
        : `Blocked by ${blockers.length} tasks`;
      const details = blockers.slice(0, 2).map(row => `${shortId(row.id)} (${taskStateMeta(row).label})`);
      const conditions = blockers.slice(0, 2).map(row => DEPENDENCY_LABELS[row.condition]);
      return simpleSignal(text, `${text} · ${details.join(", ")} · Requires ${conditions.join(", ")}`, "blocked");
    }

    case "queued": {
      const eligible = match?.eligible ?? [];
      const compatible =
        completionPolicy === "manual"
          ? eligible.filter((worker) => worker.inventory?.executors.some((e) => e.kind !== "process"))
          : eligible;
      // The global inventory carries no explicit Space grants. A custom Space
      // can exclude every otherwise matching Worker, even when all are busy.
      const spaceId = "task" in task ? task.task.spaceId : task.spaceId;
      if (spaceId === "general" && allEligibleSlotsFull(compatible)) {
        return simpleSignal("Waiting for a free Slot", "Waiting for a free Slot", "slot");
      }
      return simpleSignal("Waiting for a Worker to claim", "Waiting for a Worker to claim", "worker");
    }

    case "starting":
      return simpleSignal(
        "Claimed · starting",
        "Claimed, holding a Slot; execution has not begun",
        "progress",
      );

    case "running": {
      if (availability.workerOnline === false) {
        return simpleSignal(
          "Running · Worker offline",
          "Last observed running; the Worker is offline and this does not prove the execution stopped",
          "stale",
        );
      }
      const steps = formatRoundStepCounts(task.rounds);
      const text = steps === "—" ? "Running · no steps reported" : `Running · ${steps} steps`;
      return {
        text,
        ariaText: steps === "—" ? "Running, no steps reported" : `Running, ${steps} reported steps completed`,
        tone: steps === "—" ? "missing-progress" : "progress",
      };
    }

    case "idle": {
      const round = currentRound(task.rounds);
      const roundText = round === null ? "" : ` · Round ${round}`;
      if (availability.workerOnline === false) {
        return simpleSignal(
          `Idle${roundText} · offline`,
          "Last observed Idle; the Worker is offline and the control channel is not confirmed",
          "stale",
        );
      }
      if (availability.controlAvailable === false) {
        return simpleSignal(
          `Idle${roundText} · control unavailable`,
          "Idle, but no usable native control channel was confirmed on the current connection",
          "stale",
        );
      }
      return simpleSignal(
        `Idle${roundText}`,
        round === null
          ? "Idle between Rounds, retaining the claim"
          : `Idle between Rounds, retaining the claim; Round ${round} settled`,
        "idle",
      );
    }

    case "closing": {
      const round = currentRound(task.rounds);
      const text = round === null ? "Closing" : `Closing · Round ${round}`;
      return simpleSignal(text, `${text}, draining accepted work before Finish`, "closing");
    }

    case "finished": {
      const steps = formatRoundStepCounts(task.rounds);
      const roundsText = task.rounds.settled > 0 ? `${task.rounds.settled} ${task.rounds.settled === 1 ? "round" : "rounds"}` : null;
      const stepsText = steps === "—" ? null : `${steps} steps`;
      const elapsed = recordedElapsed(task);
      const tokens = [roundsText, stepsText, elapsed].filter((part): part is string => Boolean(part));
      if (tokens.length === 0) {
        return simpleSignal("End time not recorded", "End time not recorded", "finished");
      }
      const text = tokens.join(" · ");
      return simpleSignal(text, text, "finished");
    }

    case "failed": {
      const elapsed = recordedElapsed(task);
      const text = elapsed ? `Failed · ${elapsed}` : "Failed";
      return simpleSignal(text, "Execution terminated abnormally", "failed");
    }

    case "cancelled": {
      const elapsed = recordedElapsed(task);
      const answer = cancelAnswer(task.cancelState);
      const noteworthy =
        task.cancelState === "uncertain" || task.cancelState === "failed" || task.cancelState === "unsupported";
      const protectedClaim =
        task.claimedWorkerId !== null && task.claimReleasedAtMs === null
          ? "Claim protected until safe release"
          : null;
      const tokens = [
        noteworthy ? answer : null,
        protectedClaim,
        elapsed,
      ].filter((part): part is string => Boolean(part));
      const text = tokens.join(" · ");
      return {
        text,
        ariaText: protectedClaim ? `${answer} · ${protectedClaim}${elapsed ? ` · ${elapsed}` : ""}` : elapsed ? `${answer} · ${elapsed}` : answer,
        tone: "cancel",
      };
    }
  }
}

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

/** Card, list and workbench facts with the Task's served `kind` and `status` pair. */
export type TaskPresentation = TaskPresentationFields & TaskState;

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
 * Hub's served booleans; a coordination Task has neither. A missing control
 * channel stays `false` rather than assumed usable.
 */
function availabilityOf(task: TaskTreeSource): TaskAvailability {
  if (task.kind === "coordination") {
    return { workerOnline: null, controlAvailable: null };
  }
  return {
    workerOnline: typeof task.workerOnline === "boolean" ? task.workerOnline : null,
    controlAvailable: typeof task.controlAvailable === "boolean" ? task.controlAvailable : null,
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
  const progress = progressPresentation(rounds, executionStatusOf(task));
  const nowMs = context.nowMs ?? Date.now();
  const missingCapabilities = match?.missing ?? [];
  const roundNumber = currentRound(rounds);
  const plan = context.roundsById?.get(task.id);
  const currentPlan = task.status === "running" && plan && !plan.settled && plan.number === roundNumber &&
    plan.updatedAtMs === task.updatedAtMs ? plan : null;
  const graph = context.graph;
  const upstream = blockers.length === 1 ? graph?.byId.get(blockers[0].id) : undefined;
  const upstreamWorker = upstream?.claimedWorkerId && workerById.get(upstream.claimedWorkerId);
  const upstreamPlan = upstream && context.roundsById?.get(upstream.id);
  const waiting = upstream?.blockedBy?.length === 1 ? upstream.blockedBy[0] : undefined;
  const blockerDetail = upstream && upstream.status === blockers[0].status ? {
    worker: upstreamWorker ? workerLabel(upstreamWorker) : undefined,
    plan: upstream.status === "running" && upstream.workerOnline !== false && upstreamPlan && !upstreamPlan.settled &&
      upstreamPlan.updatedAtMs === upstream.updatedAtMs && upstreamPlan.number === upstream.rounds?.current ? upstreamPlan : undefined,
    waitingOn: waiting ? graph?.byId.get(waiting.taskId)?.title : undefined,
  } : null;
  return {
    blockerDetail,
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
    elapsed: formatElapsed(task, executionStatusOf(task), nowMs),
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
    ...taskStateOf(task),
    statusLabel: taskStateMeta(task).label,
    statusTone: taskStateMeta(task).tone,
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
