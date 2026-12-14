/**
 * Browsable Round history for one Task.
 *
 * The history is a bounded, ascending list from `GET /v1/tasks/{id}/rounds`
 * with a Load more continuation; selecting a Round reads its detail and a
 * round-filtered Activity page. Every fact is the Hub's: a settled Round is not
 * "all steps done", an unreported usage stays absent, and an open Round is
 * labelled Open rather than assumed running. The list keeps its scroll position
 * while detail reads; only the explicit Round selection changes the reader.
 */

import { useId, useState } from "react";
import type { RefObject } from "react";
import { ChevronRight, Clock } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { RoundSummary, TaskRecord } from "../../api/types";
import {
  formatCount,
  formatDuration,
  formatRelativeTime,
  formatRoundCounts,
} from "../../format";
import { roundOutcomeLabel, formatRoundTotals } from "../../model/taskRounds";
import { tokenCount } from "../../model/triage";
import { useRoundDetail, useRoundHistory } from "../../state/useRoundHistory";
import { useActivityAutoRead } from "../../state/useActivityAutoRead";
import type { ActivityHint } from "../../state/useTaskActivity";
import { useTaskActivity } from "../../state/useTaskActivity";
import { DetailSection } from "./DetailSection";
import { MarkdownText } from "./MarkdownText";
import { PlanSection } from "./ExecutionPlan";
import { ActivityTabView } from "./ActivityTabView";

function RoundRow({
  round,
  open,
  selected,
  onSelect,
}: {
  readonly round: RoundSummary;
  readonly open: boolean;
  readonly selected: boolean;
  readonly onSelect: () => void;
}) {
  const usage = tokenCount(round.usage);
  return (
    <li>
      <button
        type="button"
        className="round-row"
        data-selected={selected || undefined}
        data-open={open || undefined}
        aria-pressed={selected}
        aria-label={`Round ${round.number}, ${roundOutcomeLabel(round.reason, round.endedAtMs)}`}
        onClick={onSelect}
      >
        <ChevronRight size={12} className="round-row-chevron" aria-hidden />
        <span className="round-row-number mono">Round {round.number}</span>
        <span className="round-row-outcome">{roundOutcomeLabel(round.reason, round.endedAtMs)}</span>
        <span className="round-row-steps tabular">{formatRoundCounts(round.knownSteps, round.completedSteps)} steps</span>
        <span className="round-row-time tabular" title={new Date(round.startedAtMs).toLocaleString()}>
          {open ? "open" : `${formatDuration(round.startedAtMs, round.endedAtMs)}`}
        </span>
        <span className="round-row-usage tabular" title={usage === null ? "Usage not reported" : "Reported token total"}>
          {usage === null ? "— tok" : `${formatCount(usage)} tok`}
        </span>
      </button>
    </li>
  );
}

function RoundDetailView({
  task,
  number,
  clientRef,
  activityHint,
  onCopyText,
}: {
  readonly task: TaskRecord;
  readonly number: number;
  readonly clientRef: RefObject<HubClient | null>;
  readonly activityHint: ActivityHint | null;
  readonly onCopyText: (label: string, text: string) => void;
}) {
  const { detail, loading, error } = useRoundDetail({
    taskId: task.id,
    number,
    clientRef,
    revision: task.updatedAtMs,
  });
  const activity = useTaskActivity({ taskId: task.id, clientRef, round: number });
  useActivityAutoRead(activity, {
    taskId: task.id,
    activityCount: task.activityCount,
    active: true,
    hint: activityHint,
  });

  if (loading && detail === null) {
    return <p className="reading-empty" role="status">Loading Round {number}…</p>;
  }
  if (error !== null) {
    return <p className="reading-empty" role="alert">{error}</p>;
  }
  if (detail === null) {
    return <p className="reading-empty" role="status">Round {number} was not found.</p>;
  }
  const usage = tokenCount(detail.usage);
  return (
    <div className="round-detail">
      <DetailSection
        className="round-detail-summary"
        title={`Round ${detail.number}`}
        meta={
          <span>
            {roundOutcomeLabel(detail.reason, detail.endedAtMs)}
            {detail.requestId === null ? null : ` · request ${detail.requestId}`}
          </span>
        }
      >
        <dl className="round-detail-facts">
          <div>
            <dt>Started</dt>
            <dd>{formatRelativeTime(detail.startedAtMs)}</dd>
          </div>
          <div>
            <dt>Ended</dt>
            <dd>{detail.endedAtMs === null ? "Open" : formatRelativeTime(detail.endedAtMs)}</dd>
          </div>
          <div>
            <dt>Steps</dt>
            <dd className="tabular">{formatRoundCounts(detail.knownSteps, detail.completedSteps)}</dd>
          </div>
          <div>
            <dt>Usage</dt>
            <dd className="tabular">{usage === null ? "Not reported" : `${formatCount(usage)} tok`}</dd>
          </div>
        </dl>
      </DetailSection>
      <PlanSection
        steps={detail.progress}
        status={task.kind === "execution" ? task.status : "finished"}
        roundNumber={detail.number}
        live={detail.endedAtMs === null}
      />
      <DetailSection title="Round result">
        {detail.result === null || detail.result.trim() === "" ? (
          <p className="reading-empty" role="status">No complete result was captured for this Round.</p>
        ) : (
          <MarkdownText markdown={detail.result} />
        )}
      </DetailSection>
      <DetailSection title="Round activity">
        <ActivityTabView task={task} activity={activity} onCopyText={onCopyText} round={number} groupNative />
      </DetailSection>
    </div>
  );
}

export function RoundHistoryView({
  task,
  clientRef,
  activityHint = null,
  onCopyText,
}: {
  readonly task: TaskRecord;
  readonly clientRef: RefObject<HubClient | null>;
  readonly activityHint?: ActivityHint | null;
  readonly onCopyText: (label: string, text: string) => void;
}) {
  const { rounds, loading, loadingMore, error, hasMore, loadMore, retry, awaitingFirstPage } = useRoundHistory({
    taskId: task.id,
    clientRef,
    revision: task.rounds.observed * 1_000_000 + task.rounds.settled,
  });
  // The newest Round may be beyond the first page. Its number follows from the
  // gapless, Task-local sequence, even before that page has loaded.
  const [choice, setChoice] = useState<{ taskId: string; number: number } | null>(null);
  const selectedNumber = choice?.taskId === task.id ? choice.number : task.rounds.current ?? (task.rounds.observed || null);
  const listId = useId();
  const pending = loading || (rounds.length === 0 && awaitingFirstPage);

  return (
    <div className="round-history">
      <section className="round-history-list" aria-label="Round history">
        <header className="round-history-head">
          <span className="round-history-title">Rounds</span>
          <span className="round-history-count tabular" title="Settled / observed Rounds">
            {formatRoundTotals(task.rounds)}
          </span>
          <span className="round-history-active tabular" title="Measured execution across Rounds">
            <Clock size={12} aria-hidden /> {task.rounds.activeMs > 0 ? formatDuration(0, task.rounds.activeMs) : "—"}
          </span>
        </header>
        {error !== null ? (
          <div className="alert alert-error" role="alert">
            <span>{error}</span>
            <button type="button" className="button button-sm" onClick={() => void retry()}>
              Retry
            </button>
          </div>
        ) : rounds.length === 0 ? (
          <p className="reading-empty" role="status">
            {pending ? "Loading Rounds…" : "No Rounds yet. A Round opens when execution actually begins."}
          </p>
        ) : (
          <ul id={listId} className="round-list" aria-label="Rounds">
            {rounds.map((round) => (
              <RoundRow
                key={round.number}
                round={round}
                open={round.endedAtMs === null}
                selected={round.number === selectedNumber}
                onSelect={() => setChoice({ taskId: task.id, number: round.number })}
              />
            ))}
          </ul>
        )}
        {hasMore ? (
          <button
            type="button"
            className="button button-sm round-more"
            aria-busy={loadingMore ? "true" : undefined}
            disabled={loadingMore}
            onClick={() => void loadMore()}
          >
            {loadingMore ? "Loading…" : "Load more Rounds"}
          </button>
        ) : null}
      </section>
      <section className="round-history-detail" aria-label="Selected Round">
        {selectedNumber === null ? (
          <p className="reading-empty" role="status">Select a Round to read its plan, result and Activity.</p>
        ) : (
          <RoundDetailView
            key={`${task.id}:${selectedNumber}`}
            task={task}
            number={selectedNumber}
            clientRef={clientRef}
            activityHint={activityHint}
            onCopyText={onCopyText}
          />
        )}
      </section>
    </div>
  );
}
