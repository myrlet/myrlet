import { Button } from "../shared/ui/Button";
import { useRef, useState } from "react";
import type { AnswerInboxRequest, InboxMessage } from "../api/types";
import { formatTimestamp } from "../format";
import { Kbd } from "./Kbd";

export type DecisionDraft = { choice: string | null; custom: boolean; text: string };

interface Props {
  message: InboxMessage;
  title: string;
  drafts: Map<string, DecisionDraft>;
  disabled: boolean;
  submitting: boolean;
  error?: string;
  onAnswer: (answer: AnswerInboxRequest) => void;
}

/** Drafts live for the lifetime of this Inbox. */
export function InboxDecision({ message, title, drafts, disabled, submitting, error, onAnswer }: Props) {
  const { decision, answer, withdrawnAtMs, id } = message;
  const [draft, setDraft] = useState<DecisionDraft>(() => drafts.get(id) ?? { choice: null, custom: false, text: "" });
  const [review, setReview] = useState<AnswerInboxRequest | null>(null);
  const returnTo = useRef<"textarea" | "radio" | "submit" | null>(null);
  const receipt = useRef<HTMLElement>(null);
  function update(changes: Partial<DecisionDraft>) {
    const next = { ...draft, ...changes };
    drafts.set(id, next);
    setDraft(next);
  }
  if (!decision) return null;
  if (answer) {
    const { outcome, reason, startsRound, roundNumber, requestId } = answer.appendResult;
    return <section ref={receipt} tabIndex={-1} className="inbox-decision-receipt" aria-label="Recorded answer">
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
  if (review) {
    const choice = decision.choices.find(option => option.id === review.choiceId);
    return <section ref={receipt} tabIndex={-1} className="inbox-decision-receipt" aria-label="Review answer" aria-busy={submitting}>
      <strong>Confirm answer to #{message.taskId}</strong>
      {title !== message.taskId && <span>{title}</span>}
      <p>{choice ? choice.label : review.text}</p>
      {choice && <span className="inbox-decision-meta">Choice ID <code>{choice.id}</code></span>}
      <span className="inbox-decision-meta">This answer is permanent and will be forwarded once. It won’t mark the message read.</span>
      {error && <p className="alert alert-error" role="alert">{error}</p>}
      <div className="inbox-decision-actions">
        <Button autoFocus disabled={submitting} onClick={() => setReview(null)}>Go back</Button>
        <Button variant="primary" disabled={disabled} onClick={() => {
          // The same section stays mounted as the buttons disable and the receipt arrives.
          receipt.current?.focus({ preventScroll: true });
          onAnswer(review);
        }}>
          {submitting ? "Submitting…" : "Confirm"}
        </Button>
      </div>
    </section>;
  }
  return <form className="inbox-decision-form" aria-label="Decision request" aria-busy={submitting || undefined} onSubmit={event => {
    event.preventDefault();
    if (disabled || !payload) return;
    const opener = event.currentTarget.querySelector(":focus");
    returnTo.current = opener?.matches("textarea") ? "textarea" : opener?.matches("input[type=radio]") ? "radio" : "submit";
    setReview(payload);
  }}>
    {decision.choices.length > 0 && <>
      <div className="inbox-choice-list" role="radiogroup" aria-label="Decision choices">
        {decision.choices.map((choice, i) => (
          <label key={choice.id} className="inbox-choice-btn">
            <input type="radio" name="decision" value={choice.id} disabled={disabled}
              autoFocus={returnTo.current === "radio" && draft.choice === choice.id}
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
    {writing && <textarea autoFocus={returnTo.current === "textarea"} aria-label="Free-text response" className="input inbox-decision-textarea" rows={3}
      placeholder="Write a reply to this task…" value={draft.text} disabled={disabled}
      onChange={event => update({ text: event.target.value })} />}
    {error && <p className="alert alert-error" role="alert">{error}</p>}
    <div className="inbox-decision-actions">
      <span>One reply · shared read status stays unchanged</span>
      <Button autoFocus={returnTo.current === "submit"} type="submit" variant="primary" size="sm" disabled={disabled || !payload}
        aria-keyshortcuts="Meta+Enter Control+Enter">
        {submitting ? "Submitting…" : <>Review <span aria-hidden="true">⌘↵</span></>}
      </Button>
    </div>
  </form>;
}
