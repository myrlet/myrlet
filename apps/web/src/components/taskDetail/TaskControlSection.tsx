/**
 * Live control for a dispatched, interactive Task.
 *
 * The section is a faithful mirror of the Worker's transient state: it never
 * invents a condition, never calls a queued message delivered, and offers
 * actions only when the reported capabilities and condition allow them. The
 * live condition is polled by `useTaskControl`; nothing is persisted.
 */

import { useEffect, useState } from "react";
import type { FormEvent } from "react";
import type { RefObject } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  CircleSlash,
  LoaderCircle,
  Pause,
  Play,
  Send,
} from "lucide-react";

import type { HubClient } from "../../api/client";
import type {
  AppendDelivery,
  ExecutionControlState,
  TaskControlReply,
  TaskRecord,
} from "../../api/types";
import { useTaskControl } from "../../state/useTaskControl";
import {
  CONDITION_LABELS,
  CONTROL_REASON_LABELS,
  describeControlAnswer,
  formatRemaining,
} from "./controlPresentation";
import "./task-control.css";

/** The executor kinds with a native interactive interface. */
const INTERACTIVE_EXECUTORS = new Set(["claude", "codex", "pi"]);

/** Only a dispatched Task whose executor is a native interactive Harness. */
export function isLiveControlTask(task: TaskRecord): boolean {
  if (task.status !== "dispatched") return false;
  const kind = task.run?.executorKind ?? task.executorKind;
  return kind !== null && INTERACTIVE_EXECUTORS.has(kind);
}

/** Count down `waitRemainingMs` locally so the deadline does not look static. */
function useLocalCountdown(
  remainingMs: number | undefined,
  condition: ExecutionControlState["condition"] | undefined,
): number | null {
  const [remaining, setRemaining] = useState(remainingMs ?? null);

  useEffect(() => {
    setRemaining(remainingMs ?? null);
    if (remainingMs == null || condition !== "paused") return;
    const deadline = Date.now() + remainingMs;
    const timer = window.setInterval(() => {
      setRemaining(Math.max(0, deadline - Date.now()));
    }, 1_000);
    return () => window.clearInterval(timer);
  }, [remainingMs, condition]);

  return remaining;
}

function ConditionLine({ state }: { readonly state: ExecutionControlState }) {
  const remaining = useLocalCountdown(state.waitRemainingMs, state.condition);
  return (
    <div className="task-control-condition" data-condition={state.condition}>
      <span className="task-control-condition-label" data-condition={state.condition}>
        {state.condition === "pausing" ? (
          <LoaderCircle className="task-control-spinner" size={12} strokeWidth={2} aria-hidden="true" />
        ) : null}
        {CONDITION_LABELS[state.condition]}
      </span>
      <span className="task-control-fact">
        {state.turnActive ? "Turn active" : "No active turn"}
      </span>
      {state.condition === "paused" && remaining !== null ? (
        <span className="task-control-fact tabular">
          Resume within {formatRemaining(remaining)}
        </span>
      ) : null}
      {state.queuedMessages > 0 ? (
        <span className="task-control-fact tabular">Queued {state.queuedMessages}</span>
      ) : null}
      {state.heldMessages > 0 ? (
        <span className="task-control-fact tabular" title="Held by the Worker; lost if it restarts">
          Held {state.heldMessages}
        </span>
      ) : null}
    </div>
  );
}

function AnswerNotice({
  reply,
  busy,
  retryable,
  onRetry,
}: {
  readonly reply: TaskControlReply;
  readonly busy: boolean;
  readonly retryable: boolean;
  readonly onRetry: () => void;
}) {
  const text = describeControlAnswer(reply);
  return (
    <div className="task-control-answer" data-tone={text.tone} role="status">
      {text.tone === "ok" ? (
        <CheckCircle2 size={13} aria-hidden="true" />
      ) : text.tone === "error" ? (
        <CircleSlash size={13} aria-hidden="true" />
      ) : (
        <AlertTriangle size={13} aria-hidden="true" />
      )}
      <div className="task-control-answer-body">
        <span className="task-control-answer-headline">{text.headline}</span>
        {text.detail !== null ? (
          <span className="task-control-answer-detail">{text.detail}</span>
        ) : null}
      </div>
      {retryable ? (
        <button
          type="button"
          className="button button-sm task-control-retry"
          onClick={onRetry}
          disabled={busy}
          title="Re-send the same request ID; the Worker answers from its recorded window"
        >
          Retry same request
        </button>
      ) : null}
    </div>
  );
}

export interface TaskControlSectionProps {
  readonly task: TaskRecord;
  readonly clientRef: RefObject<HubClient | null>;
  /** False while the live Hub session is disconnected; no read can start. */
  readonly active: boolean;
}

export function TaskControlSection({ task, clientRef, active }: TaskControlSectionProps) {
  const liveTask = isLiveControlTask(task);
  const enabled = active && liveTask && clientRef.current !== null;
  const control = useTaskControl({ taskId: task.id, active: enabled, clientRef });

  const [message, setMessage] = useState("");
  const [delivery, setDelivery] = useState<AppendDelivery>("followUp");
  const [resumeMessage, setResumeMessage] = useState("");

  const reply = control.answer?.reply ?? null;
  const state = control.state;
  const capabilities = state?.capabilities ?? null;
  const condition = state?.condition ?? null;

  if (!liveTask) return null;

  const paused = condition === "paused";
  const canPause = capabilities?.pause === true && condition === "running";
  const canResume = capabilities?.resume === true && paused;
  /* Steering needs an actively running turn; pausing or closing has none. */
  const steerAvailable =
    capabilities?.steer === true && condition === "running" && state?.turnActive === true;
  /* Append needs a live connection and a condition that still accepts input. A
     closing execution accepts only cancellation, so the form is disabled. */
  const inputAccepted = condition !== "closing";
  const canAppend =
    enabled &&
    state !== null &&
    inputAccepted &&
    (capabilities?.followUp === true || steerAvailable);
  const appendAllowed = canAppend && message.trim() !== "" && !control.busy;
  /* Codex interrupts only the agent turn: tool children may keep running, so the
     caveat stays visible whenever the Harness reports it, not just in an answer. */
  const toolsMayContinue = capabilities?.pauseStopsTools === false;

  /**
   * A status read that answered anything but `accepted` is stated honestly;
   * `unavailable` gets its own wording, other outcomes name what was answered.
   */
  const unavailableStatus =
    control.status !== null && control.status.outcome !== "accepted" ? control.status : null;

  const submitAppend = (event: FormEvent) => {
    event.preventDefault();
    if (!appendAllowed) return;
    const chosen: AppendDelivery = steerAvailable && delivery === "steer" ? "steer" : "followUp";
    /* Keep the draft until the answer is definitive: an ambiguous failure keeps
       the same request for a same-ID retry and must not lose the text. */
    void control.append(message, chosen).then((definitive) => {
      if (definitive) setMessage("");
    });
  };

  return (
    <section className="task-control-section" aria-label="Live control" data-outcome={reply?.outcome}>
      <div className="task-section-head">
        <h3>Live control</h3>
        <span className="task-section-meta">Transient · not persisted by the Hub</span>
      </div>

      {!enabled ? (
        <div className="task-control-unavailable" role="status">
          <span>Live control unavailable — the Hub connection is not live.</span>
        </div>
      ) : control.statusError !== null ? (
        <div className="task-control-unavailable" role="status">
          <AlertTriangle size={12} aria-hidden="true" />
          <span>{control.statusError}</span>
          <button type="button" className="button button-sm" onClick={() => void control.refresh()}>
            Retry
          </button>
        </div>
      ) : state !== null ? (
        <ConditionLine state={state} />
      ) : unavailableStatus !== null ? (
        <div className="task-control-unavailable" role="status">
          <span>
            {unavailableStatus.outcome === "unavailable"
              ? "Live control unavailable"
              : `Live control ${unavailableStatus.outcome}`}
            {unavailableStatus.reason !== undefined
              ? ` — ${CONTROL_REASON_LABELS[unavailableStatus.reason]}`
              : ""}
          </span>
        </div>
      ) : (
        <p className="task-control-muted">Reading live condition…</p>
      )}

      {enabled && capabilities !== null ? (
        <div className="task-control-actions">
          <button
            type="button"
            className="button button-sm"
            onClick={() => void control.pause()}
            disabled={!canPause || control.busy}
            title={
              capabilities.pause === false
                ? "This Harness does not offer Pause"
                : "Pause is available while the execution is running"
            }
          >
            <Pause size={12} aria-hidden="true" />
            <span>Pause</span>
          </button>
          <button
            type="button"
            className="button button-sm"
            onClick={() => void control.resume(resumeMessage)}
            disabled={!canResume || control.busy}
            title={
              capabilities.resume === false
                ? "This Harness does not offer Resume"
                : "Resume is available only while paused"
            }
          >
            <Play size={12} aria-hidden="true" />
            <span>Resume</span>
          </button>
        </div>
      ) : null}

      {toolsMayContinue && (condition === "running" || paused) ? (
        <div className="task-control-caveat" role="note">
          <AlertTriangle size={12} aria-hidden="true" />
          <span>
            Pause stops the agent turn only; tool processes started by the Harness may keep
            running until the Task finishes.
          </span>
        </div>
      ) : null}

      {paused && capabilities?.resume === true ? (
        <label className="task-control-resume-message">
          <span className="task-control-label">Message for the continued turn (optional)</span>
          <input
            className="input task-control-input"
            value={resumeMessage}
            onChange={(event) => setResumeMessage(event.target.value)}
            disabled={control.busy}
            placeholder="Continue with…"
          />
        </label>
      ) : null}

      <form className="task-control-append" onSubmit={submitAppend}>
        <label className="task-control-label" htmlFor={`task-control-message-${task.id}`}>
          Append message
        </label>
        <textarea
          id={`task-control-message-${task.id}`}
          className="task-control-textarea"
          value={message}
          onChange={(event) => setMessage(event.target.value)}
          rows={3}
          disabled={!canAppend || control.busy}
          placeholder={
            canAppend
              ? "Add instructions to the running execution"
              : "Appending is unavailable in the current condition"
          }
        />
        <div className="task-control-append-footer">
          <fieldset className="task-control-delivery" disabled={!canAppend || control.busy}>
            <legend className="visually-hidden">Delivery</legend>
            <label className="task-control-radio">
              <input
                type="radio"
                name={`task-control-delivery-${task.id}`}
                value="followUp"
                checked={delivery === "followUp"}
                onChange={() => setDelivery("followUp")}
              />
              <span>Follow-up</span>
            </label>
            <label
              className="task-control-radio"
              title={steerAvailable ? undefined : "This Harness cannot steer an active turn"}
            >
              <input
                type="radio"
                name={`task-control-delivery-${task.id}`}
                value="steer"
                checked={delivery === "steer"}
                disabled={!steerAvailable}
                onChange={() => setDelivery("steer")}
              />
              <span>Steer</span>
            </label>
          </fieldset>
          <button
            type="submit"
            className="button button-sm button-primary"
            disabled={!appendAllowed}
          >
            <Send size={12} aria-hidden="true" />
            <span>Append</span>
          </button>
        </div>
      </form>

      {control.error !== null ? (
        <div className="task-control-answer" data-tone="error" role="alert">
          <CircleSlash size={13} aria-hidden="true" />
          <div className="task-control-answer-body">
            <span className="task-control-answer-headline">Request not sent</span>
            <span className="task-control-answer-detail">{control.error}</span>
          </div>
        </div>
      ) : null}

      {reply !== null ? (
        <AnswerNotice
          reply={reply}
          busy={control.busy}
          retryable={control.retryable}
          onRetry={() => void control.retryUncertain()}
        />
      ) : null}
    </section>
  );
}
