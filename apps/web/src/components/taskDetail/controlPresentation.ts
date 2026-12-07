/**
 * Honest wording for live control answers.
 *
 * The Hub and Worker never deliver a verdict: `accepted` says the operation was
 * taken, not that a message was consumed, and `uncertain` says the effect is
 * unknown. These helpers keep that distinction visible in the UI; they never
 * turn a reason into a success claim.
 */

import type {
  AppendDelivery,
  ControlOutcome,
  ControlReason,
  ExecutionCondition,
  TaskControlReply,
} from "../../api/types";

export const CONTROL_OUTCOME_LABELS: Readonly<Record<ControlOutcome, string>> = {
  accepted: "Accepted",
  rejected: "Rejected",
  unsupported: "Unsupported",
  unavailable: "Unavailable",
  uncertain: "Uncertain",
};

/** One plain sentence per closed-set reason. */
export const CONTROL_REASON_LABELS: Readonly<Record<ControlReason, string>> = {
  taskNotDispatched: "The Task is not dispatched.",
  workerOffline: "The claiming Worker is offline, so nothing was sent.",
  noLiveExecution: "The Worker holds no live execution for this Task.",
  controlChannelLost: "The native control channel was lost (for example after a Worker restart).",
  notInteractive: "This executor has no interactive interface.",
  notSupported: "The Harness does not offer this operation.",
  closing: "Handling is closing; only cancellation is accepted.",
  alreadyPaused: "The execution is already paused.",
  notPaused: "The execution is not paused.",
  pausePending: "A Pause was sent and its interruption is not confirmed yet.",
  noActiveTurn: "No native turn is active, so there is nothing to interrupt.",
  heldByWorker: "Queued by the Worker; not yet delivered.",
  toolsMayContinue: "Agent turn stopped; tool processes may still be running.",
  interruptUnconfirmed: "The interrupt was sent, but its native confirmation did not arrive.",
  nativeDeliveryUnknown: "The native write or its response could not be observed.",
  nativeRejected: "The Harness refused the request after delivery.",
  waitExpired: "The bounded paused wait has expired.",
  queueFull: "The Worker's held-message queue is full.",
  replyTimeout: "The Worker did not answer in time.",
  connectionChanged: "The Worker connection changed while the request was outstanding.",
  requestInFlight: "A request with this ID is still being processed.",
  controlBusy: "Another control request for this Task is still outstanding.",
  requestIdReused: "This request ID was already used for a different request.",
};

/** How an append answer reached (or may reach) the Harness. */
export function deliveryLabel(delivery: AppendDelivery | undefined): string {
  if (delivery === "steer") {
    return "Accepted for native steering; delivery to the active turn is not confirmed.";
  }
  return "Accepted as a follow-up; it has not been delivered yet.";
}

export const CONDITION_LABELS: Readonly<Record<ExecutionCondition, string>> = {
  running: "Running",
  pausing: "Pausing…",
  paused: "Paused",
  closing: "Closing",
};

export interface ControlAnswerText {
  /** Short verdict line, e.g. `Accepted · Pause`. */
  readonly headline: string;
  /** The reason/caveat, if any, stated in plain language. */
  readonly detail: string | null;
  /** `true` for outcomes that tell the operator to wait or retry deliberately. */
  readonly tone: "ok" | "warn" | "error";
}

const OPERATION_LABELS = {
  pause: "Pause",
  resume: "Resume",
  append: "Append message",
  status: "Status",
} as const;

/**
 * Explain one control answer. Accepted messages must never read as consumed:
 * the delivery line and `heldByWorker` caveat state what is actually known.
 */
export function describeControlAnswer(
  reply: TaskControlReply,
): ControlAnswerText {
  const operation = OPERATION_LABELS[reply.operation];
  const headline = `${CONTROL_OUTCOME_LABELS[reply.outcome]} · ${operation}`;
  const reason = reply.reason === undefined ? null : CONTROL_REASON_LABELS[reply.reason];

  if (reply.outcome === "accepted") {
    const caveats: string[] = [];
    if (reply.operation === "append") {
      caveats.push(deliveryLabel(reply.delivery));
    }
    if (reply.reason !== undefined) {
      caveats.push(reason ?? "");
    }
    return {
      headline,
      detail: caveats.length === 0 ? null : caveats.join(" "),
      tone: reply.reason === "toolsMayContinue" || reply.reason === "heldByWorker" ? "warn" : "ok",
    };
  }

  const tone =
    reply.outcome === "uncertain"
      ? "warn"
      : reply.outcome === "rejected" || reply.outcome === "unsupported"
        ? "error"
        : "warn";
  return { headline, detail: reason, tone };
}

/** `3m 5s`, `45s`, or `0s` for a local countdown. */
export function formatRemaining(ms: number): string {
  const totalSeconds = Math.max(0, Math.ceil(ms / 1_000));
  if (totalSeconds < 60) {
    return `${totalSeconds}s`;
  }
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (minutes < 60) {
    return seconds === 0 ? `${minutes}m` : `${minutes}m ${seconds}s`;
  }
  const hours = Math.floor(minutes / 60);
  const remainder = minutes % 60;
  return remainder === 0 ? `${hours}h` : `${hours}h ${remainder}m`;
}
