import { Button } from "../shared/ui/Button";
import { useState, type RefObject } from "react";
import type { AnswerInboxRequest, InboxMessage } from "../api/types";
import { formatTimestamp } from "../format";
import { Kbd } from "./Kbd";

export type DecisionDraft = { choice: string | null; custom: boolean; text: string };

interface Props {
  message: InboxMessage;
  form: RefObject<HTMLFormElement | null>;
  drafts: Map<string, DecisionDraft>;
  disabled: boolean;
  submitting: boolean;
  error?: string;
  onAnswer: (answer: AnswerInboxRequest) => void;
}

/** Mounted only inside the open row. Drafts live for the lifetime of this Inbox. */
export function InboxDecision({ message, form, drafts, disabled, submitting, error, onAnswer }: Props) {
  const { decision, answer, withdrawnAtMs, id } = message;
  const [draft, setDraft] = useState<DecisionDraft>(() => drafts.get(id) ?? { choice: null, custom: false, text: "" });
  function update(changes: Partial<DecisionDraft>) {
    const next = { ...draft, ...changes };
    drafts.set(id, next);
    setDraft(next);
  }
  if (!decision) return null;
  if (answer) {
    const { outcome, reason, startsRound, roundNumber, requestId } = answer.appendResult;
    return <section className="inbox-decision-receipt" aria-label="Recorded answer">
      <p>{decision.choices.find(choice => choice.id === answer.choiceId)?.label ?? answer.choiceId ?? answer.text}</p>
      <div className="inbox-decision-meta">
        {answer.answeredBy.kind === "admin" ? "Admin" : `Worker ${answer.answeredBy.workerId}`} · {formatTimestamp(answer.answeredAtMs)}
      </div>
      <dl className="inbox-append-facts">
        <div><dt>Delivery</dt><dd className="inbox-append-outcome" data-outcome={outcome}>Append {outcome}</dd></div>
        <div><dt>Starts round</dt><dd>{startsRound ? "Yes" : "No"}</dd></div>
        {roundNumber != null && <div><dt>Round</dt><dd>{roundNumber}</dd></div>}
        {reason && <div><dt>Reason</dt><dd>{reason}</dd></div>}
        <div><dt>Request</dt><dd className="mono">{requestId}</dd></div>
      </dl>
    </section>;
  }
  // Only the originating Worker may withdraw. Admin can read the receipt.
  if (withdrawnAtMs != null) return <p className="inbox-decision-meta">Decision withdrawn · {formatTimestamp(withdrawnAtMs)}</p>;

  const writing = draft.custom || !decision.choices.length;
  const text = draft.text.trim();
  const payload: AnswerInboxRequest | null = writing ? text ? { text } : null : draft.choice ? { choiceId: draft.choice } : null;
  return <form ref={form} className="inbox-decision-form" aria-label="Decision request" aria-busy={submitting || undefined} onSubmit={event => {
    event.preventDefault();
    if (!disabled && payload) onAnswer(payload);
  }}>
    {decision.choices.length > 0 && <>
      <div className="inbox-choice-list" role="radiogroup" aria-label="Decision choices">
        {decision.choices.map((choice, i) => (
          <label key={choice.id} className="inbox-choice-btn">
            <input type="radio" name="decision" value={choice.id} disabled={disabled}
              checked={!writing && draft.choice === choice.id}
              onChange={() => update({ custom: false, choice: choice.id })} />
            <span>{choice.label}</span>
            {i < 9 && <Kbd decorative>{i + 1}</Kbd>}
          </label>
        ))}
      </div>
      <button type="button" className="inbox-custom" disabled={disabled} aria-expanded={draft.custom}
        onClick={() => update({ custom: !draft.custom, choice: null })}>
        {draft.custom ? "Close custom reply" : draft.text ? "Resume custom reply" : "Write a custom reply"}
      </button>
    </>}
    {writing && <textarea aria-label="Free-text response" className="input inbox-decision-textarea" rows={3}
      placeholder="Write a reply to this task…" value={draft.text} disabled={disabled}
      onChange={event => update({ text: event.target.value })} />}
    {error && <p className="alert alert-error" role="alert">{error}</p>}
    <div className="inbox-decision-actions">
      <span>One reply · forwarded to this task</span>
      <Button type="submit" variant="primary" size="sm" disabled={disabled || !payload}
        aria-keyshortcuts="Meta+Enter Control+Enter">
        {submitting ? "Submitting…" : <>Submit answer <span aria-hidden="true">⌘↵</span></>}
      </Button>
    </div>
  </form>;
}
