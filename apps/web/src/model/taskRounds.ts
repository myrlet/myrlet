/**
 * Round history and lifecycle facts for the workbench, derived from the Hub's
 * own Round statistics. Pure projections only: nothing here infers a Round
 * boundary, completion, or connectivity the Hub did not report.
 *
 * Distinctions the UI must keep:
 * - **Active time** is measured execution (`rounds.activeMs`); **elapsed** is
 *   wall-clock since creation/claim, which keeps growing between Rounds and
 *   while Idle. They are never substituted for one another.
 * - A settled Round is not "all steps done"; `knownSteps` counts only what was
 *   reported, and `completedSteps` may be lower.
 * - `unknown` usage is `null`, never `0`.
 */

import type {
  RoundEndReason,
  RoundStats,
  RoundSummary,
  TaskState,
  TaskStatus,
} from "../api/types";
import { formatDuration } from "../format";
import { isLiveStatus } from "./taskState";

/** The open Round number, if one is open. */
export function currentRound(rounds: RoundStats | null): number | null {
  return rounds?.current ?? null;
}

/**
 * `active/total` Rounds from the derived statistics. `observed` counts every
 * Round the Hub knows, `settled` those with an end. `—` when none.
 */
export function formatRoundTotals(rounds: RoundStats | null): string {
  if (rounds === null || rounds.observed === 0) {
    return "—";
  }
  return `${rounds.settled}/${rounds.observed}`;
}

/** Active execution time from measured Rounds; `—` when nothing was measured. */
export function formatActiveTime(rounds: RoundStats | null): string {
  if (rounds === null || rounds.activeMs <= 0) {
    return "—";
  }
  return formatDuration(0, rounds.activeMs);
}

/**
 * Wall-clock time since the Task was claimed. This is elapsed time, never
 * measured active time, so it is labelled separately and keeps growing between
 * Rounds and while Idle. A projection without a claim stamp reports nothing.
 */
export function formatElapsed(
  task: { readonly createdAtMs: number; readonly claimedAtMs?: number | null },
  status: TaskStatus | null,
  nowMs: number,
): string | null {
  const start = task.claimedAtMs ?? null;
  if (status === null || !isLiveStatus(status) || start === null || !Number.isFinite(start)) {
    return null;
  }
  return formatDuration(start, nowMs);
}

export interface RoundStateFacts {
  /** Short status headline, reused by the workbench and card signals. */
  readonly headline: string;
  /** Longer sentence naming the state's meaning without implying success. */
  readonly detail: string;
}

/**
 * The single truthful reading of a claimed Task's state, including Idle and
 * Closing. A live state is never described as completed; an offline Worker does
 * not prove the execution ended.
 */
export function roundStateFacts(
  state: TaskState,
  facts: {
    readonly workerOnline: boolean | null;
    readonly controlAvailable: boolean | null;
    readonly roundNumber: number | null;
  },
): RoundStateFacts | null {
  if (state.kind !== "execution") return null;
  const { roundNumber, workerOnline, controlAvailable } = facts;
  const roundText = roundNumber === null ? "" : ` · Round ${roundNumber}`;
  switch (state.status) {
    case "starting":
      return {
        headline: `Starting${roundText}`,
        detail: "A Worker holds this Task's Slot; execution has not begun yet.",
      };
    case "running":
      return {
        headline: `Running${roundText}`,
        detail:
          workerOnline === false
            ? "Last observed running. The Worker is offline; this does not prove the execution stopped."
            : "The Worker reports actual execution in this Round.",
      };
    case "idle":
      return {
        headline: `Idle${roundText}`,
        detail:
          controlAvailable === false
            ? "Idle but the native control channel is not confirmed usable. Idle is availability between Rounds, not completion."
            : "Between Rounds, retaining the claim and Slot. Idle is availability for input, not completion.",
      };
    case "closing":
      return {
        headline: `Closing${roundText}`,
        detail: "Close was requested; accepted work drains before the Worker reports Finish.",
      };
    default:
      return null;
  }
}

/** A settled Round's ending, or an explicit "open" marker. Unknown stays unknown. */
export function roundOutcomeLabel(
  reason: RoundEndReason | null,
  endedAtMs: number | null,
): string {
  if (endedAtMs === null) return "Open";
  switch (reason) {
    case "idle":
      return "Settled · Idle";
    case "closed":
      return "Settled · Closed";
    case "terminated":
      return "Settled · Terminated";
    case "cancelled":
      return "Settled · Cancelled";
    case "timeout":
      return "Settled · Timeout";
    default:
      return "Settled";
  }
}

/** Sort a Round page's summaries ascending by number, without dropping any. */
export function ascendingRounds(rounds: readonly RoundSummary[]): RoundSummary[] {
  return [...rounds].sort((a, b) => a.number - b.number);
}
