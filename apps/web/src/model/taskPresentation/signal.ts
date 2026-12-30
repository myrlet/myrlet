/**
 * Task status signal: the one concise headline, aria wording and tone for a
 * Task's served status. Signals never infer completion from missing data.
 */

import type { ExecutionCompletionPolicy } from "../../api/types";
import {
  CANCEL_STATE_LABELS,
  DEPENDENCY_LABELS,
  formatDuration,
  formatRoundStepCounts,
  taskStateMeta,
} from "../../format";
import type { CancelState } from "../../api/types";
import { shortId } from "../shortId";
import { currentRound } from "../taskRounds";
import type { DependencyRow } from "../taskRelations";
import { allEligibleSlotsFull, matchCapabilities } from "../taskRouting";
import type { TaskTreeSource } from "../taskIndex";

export type TaskSignalTone =
  | "unknown"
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
  | "cancel";

export interface TaskSignal {
  readonly text: string;
  readonly ariaText: string;
  readonly tone: TaskSignalTone;
}

export function simpleSignal(text: string, ariaText: string, tone: TaskSignalTone): TaskSignal {
  return { text, ariaText, tone };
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

/** Per-Task connectivity facts the Hub reported; `null` means not reported. */
export interface TaskAvailability {
  readonly workerOnline: boolean | null;
  readonly controlAvailable: boolean | null;
}

function missingCapabilitySignal(
  match: NonNullable<ReturnType<typeof matchCapabilities>>,
  required: readonly string[],
): TaskSignal {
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

function blockedSignal(blockers: readonly DependencyRow[]): TaskSignal {
  if (!blockers.length) {
    return simpleSignal("Waiting on prerequisites", "Waiting on prerequisites", "blocked");
  }
  const first = blockers[0];
  const text = blockers.length === 1
    ? `Blocked by ${first.title === shortId(first.id) ? "1 task" : first.title}`
    : `Blocked by ${blockers.length} tasks`;
  const details = blockers.slice(0, 2).map(row => `${shortId(row.id)} (${taskStateMeta(row.status)?.label ?? "Unknown"})`);
  const conditions = blockers.slice(0, 2).map(row => DEPENDENCY_LABELS[row.condition]);
  return simpleSignal(text, `${text} · ${details.join(", ")} · Requires ${conditions.join(", ")}`, "blocked");
}

function queuedSignal(
  task: TaskTreeSource,
  match: ReturnType<typeof matchCapabilities> | null,
  completionPolicy: ExecutionCompletionPolicy | undefined,
): TaskSignal {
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

function runningSignal(task: TaskTreeSource, availability: TaskAvailability): TaskSignal {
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

function idleSignal(task: TaskTreeSource, availability: TaskAvailability): TaskSignal {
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

function closingSignal(task: TaskTreeSource): TaskSignal {
  const round = currentRound(task.rounds);
  const text = round === null ? "Closing" : `Closing · Round ${round}`;
  return simpleSignal(text, `${text}, draining accepted work before Finish`, "closing");
}

function finishedSignal(task: TaskTreeSource): TaskSignal {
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

function cancelledSignal(task: TaskTreeSource): TaskSignal {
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

export function buildSignal(
  task: TaskTreeSource,
  match: ReturnType<typeof matchCapabilities> | null,
  required: readonly string[],
  completionPolicy: ExecutionCompletionPolicy | undefined,
  availability: TaskAvailability,
  blockers: readonly DependencyRow[],
): TaskSignal {
  const blockedFirst = task.status === "held" && blockers.length > 0;
  if (
    !blockedFirst &&
    (task.status === "queued" || task.status === "held") &&
    match &&
    required.length &&
    !match.eligible.length
  ) {
    return missingCapabilitySignal(match, required);
  }

  switch (task.status) {
    case "draft":
      return simpleSignal("Manual trigger", "Manual trigger", "draft");
    case "held":
      return blockedSignal(blockers);
    case "queued":
      return queuedSignal(task, match, completionPolicy);
    case "starting":
      return simpleSignal(
        "Claimed · starting",
        "Claimed, holding a Slot; execution has not begun",
        "progress",
      );
    case "running":
      return runningSignal(task, availability);
    case "idle":
      return idleSignal(task, availability);
    case "closing":
      return closingSignal(task);
    case "finished":
      return finishedSignal(task);
    case "failed": {
      const elapsed = recordedElapsed(task);
      const text = elapsed ? `Failed · ${elapsed}` : "Failed";
      return simpleSignal(text, "Execution terminated abnormally", "failed");
    }
    case "cancelled":
      return cancelledSignal(task);
  }
  return simpleSignal("Unknown status", "Unknown status", "unknown");
}
