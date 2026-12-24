import { Button } from "../../shared/ui/Button";
import { useRef, type RefObject } from "react";
import { ArrowDown, ChevronRight, Copy, Fingerprint, ListChecks } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { RoundSummary, TaskRecord } from "../../api/types";
import { formatCompactDateTime, formatDuration, formatTimestamp } from "../../format";
import { roundOutcomeLabel } from "../../model/taskRounds";
import { RoundUsage } from "./TokenUsage";
import { useTaskClock } from "../../state/TaskClockContext";
import type { ActivityHint } from "../../state/useTaskActivity";
import type { useRoundDetail } from "../../state/useRoundHistory";
import { DetailSection } from "./DetailSection";
import { InlineExecutionDetails } from "./InlineExecutionDetails";
import { MarkdownText } from "./MarkdownText";
import { PlanSection } from "./ExecutionPlan";

function RoundDetailView({
  task,
  read,
  available,
  rounds,
  clientRef,
  activityHint,
  onLatest,
  onCopyText,
}: {
  readonly task: TaskRecord;
  readonly rounds?: readonly RoundSummary[];
  readonly clientRef?: RefObject<HubClient | null>;
  readonly activityHint?: ActivityHint | null;
  readonly onLatest?: () => void;
  readonly onCopyText: (label: string, text: string) => void;
  readonly read: ReturnType<typeof useRoundDetail>;
  readonly available: boolean;
}) {
  const steps = useRef<HTMLDivElement>(null);
  const nowMs = useTaskClock();
  const { detail, error } = read;
  if (error !== null) {
    return (
      <div className="alert alert-error round-load-error" role="alert">
        <span>{error}</span>
        <Button size="sm" disabled={read.loading} onClick={event => {
          event.currentTarget.closest<HTMLElement>(".round-history-detail")?.focus({ preventScroll: true });
          read.retry();
        }}>Retry</Button>
      </div>
    );
  }
  if (detail === null) {
    return (
      <p className="reading-empty" role="status">
        {available ? "Loading round…" : "Round unavailable."}
      </p>
    );
  }
  const open = detail.endedAtMs === null;
  const started = formatCompactDateTime(detail.startedAtMs);
  const ended = detail.endedAtMs === null ? null : formatCompactDateTime(detail.endedAtMs);
  const sameDate = detail.endedAtMs !== null && new Date(detail.startedAtMs).toDateString() === new Date(detail.endedAtMs).toDateString();
  const range = ended && started === ended
    ? `${started}${formatTimestamp(detail.startedAtMs).slice(-3)} → ${formatTimestamp(detail.endedAtMs).slice(-8)}`
    : ended ? `${started} → ${sameDate ? ended.slice(-5) : ended}` : started;
  const end = detail.endedAtMs ?? (nowMs >= detail.startedAtMs ? nowMs : null);
  const plan = (
    <PlanSection
      steps={detail.progress}
      status={task.kind === "execution" ? task.status : "finished"}
      roundNumber={detail.number}
      live={open}
    />
  );
  const result = detail.result?.trim() ? detail.result : null;
  const lastIdlePlan = task.status === "idle" && detail.number === task.rounds.observed && !!detail.progress?.length;
  const resultFirst = !open && !!result && !lastIdlePlan;
  const request = detail.requestId;
  return (
    <div className="round-detail">
      <DetailSection
        className="round-detail-summary"
        title={range}
        label={`Round ${detail.number}`}
        actions={onLatest && (
          <button type="button" className="task-section-link" aria-label="Go to latest" onClick={onLatest}>
            Latest <ChevronRight size={14} aria-hidden />
          </button>
        )}
        meta={
          <>
            <span>{roundOutcomeLabel(detail.reason, detail.endedAtMs)}</span>
            {request && (
              <button type="button" className="bench-copy round-request mono" aria-label="Copy request ID"
                title={`Request · ${request}`} onClick={() => onCopyText("Request ID", request)}>
                <Fingerprint size={13} aria-hidden />{request.slice(-6)}
              </button>
            )}
          </>
        }
      >
        <dl className="round-detail-facts" data-open={open || undefined}>
          <div className="visually-hidden">
            <dt>Started</dt><dd>{formatTimestamp(detail.startedAtMs)}</dd>
            {detail.endedAtMs !== null && <><dt>Ended</dt><dd>{formatTimestamp(detail.endedAtMs)}</dd></>}
          </div>
          <div className="round-duration">
            <dt>{open ? "Elapsed" : "Duration"}</dt>
            <dd className="tabular">{formatDuration(detail.startedAtMs, end)}</dd>
          </div>
          <div className={detail.usage ? undefined : "visually-hidden"}>
            <dt className="visually-hidden">Usage</dt>
            <RoundUsage usage={detail.usage} />
          </div>
          {(detail.toolCallCount != null || detail.toolDurationMs != null || detail.toolErrorCount != null) && (
            <div className="round-tools">
              <dt>Tools</dt>
              <dd className="tabular" title="Completed calls · summed tool time capped at Round duration · reported errors">
                {[
                  detail.toolCallCount != null && `${detail.toolCallCount} ${detail.toolCallCount === 1 ? "call" : "calls"}`,
                  detail.toolDurationMs != null && (detail.toolDurationMs < 1000 ? `${detail.toolDurationMs}ms` : formatDuration(0, detail.toolDurationMs)),
                  detail.toolErrorCount != null && `${detail.toolErrorCount} ${detail.toolErrorCount === 1 ? "error" : "errors"}`,
                ].filter(Boolean).join(" · ")}
              </dd>
            </div>
          )}
        </dl>
      </DetailSection>
      {!resultFirst && plan}
      {result ? (
        <DetailSection title="Result" label="Round result" className="round-result" actions={
          <>
            {resultFirst && !!detail.progress?.length && (
              <button type="button" className="bench-copy round-plan-link" aria-label="View plan"
                title="View plan" onClick={() => {
                  const target = steps.current;
                  const disclosure = target?.querySelector<HTMLDetailsElement>(".overview-plan-disclosure");
                  if (disclosure) disclosure.open = true;
                  target?.focus({ preventScroll: true });
                  target?.scrollIntoView({ block: "start" });
                }}>
                <ListChecks size={14} aria-hidden />Plan
                <ArrowDown size={12} aria-hidden />
              </button>
            )}
            <button type="button" className="bench-copy" onClick={() => onCopyText(`Round ${detail.number} result`, result)}>
              <Copy size={13} aria-hidden /> Copy
            </button>
          </>
        }>
          <MarkdownText onCopyText={onCopyText} markdown={result} />
        </DetailSection>
      ) : (
        <p className="round-result-empty" role="status">
          {open ? "No result yet." : "No complete result captured."}
        </p>
      )}
      {resultFirst && detail.progress !== null && (
        <div className="round-plan-target" ref={steps} tabIndex={-1}>{plan}</div>
      )}
      {clientRef && task.activityCount > 0 && (
        <DetailSection title="Activity" label={`Round ${detail.number} activity`} className="round-activity">
          <InlineExecutionDetails
            task={task}
            rounds={rounds ?? []}
            clientRef={clientRef}
            activityHint={activityHint}
            round={detail.number}
            groupNative
            onCopyText={onCopyText}
          />
        </DetailSection>
      )}
    </div>
  );
}

export function RoundHistoryView({
  task,
  read,
  available,
  selectedNumber,
  rounds,
  clientRef,
  activityHint,
  onLatest,
  onCopyText,
}: {
  task: TaskRecord;
  read: ReturnType<typeof useRoundDetail>;
  available: boolean;
  selectedNumber: number;
  rounds?: readonly RoundSummary[];
  clientRef?: RefObject<HubClient | null>;
  activityHint?: ActivityHint | null;
  onLatest: () => void;
  onCopyText: (label: string, text: string) => void;
}) {
  if (!selectedNumber) {
    return <p className="reading-empty" role="status">No rounds yet.</p>;
  }
  return (
    <section className="round-history-detail" tabIndex={-1} aria-label="Selected Round" key={`${task.id}:${selectedNumber}`}>
      <RoundDetailView
        task={task}
        read={read}
        available={available}
        rounds={rounds}
        clientRef={clientRef}
        activityHint={activityHint}
        onLatest={selectedNumber !== task.rounds.observed ? onLatest : undefined}
        onCopyText={onCopyText}
      />
    </section>
  );
}
