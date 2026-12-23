import { useState, type RefObject } from "react";
import { ArrowUpRight, ChevronRight } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { RoundSummary, TaskRecord } from "../../api/types";
import { formatCompactDateTime, formatTimestamp } from "../../format";
import { activityDurationReferences } from "../../model/activityTiming";
import { hasResult } from "../../model/taskResult";
import { useActivityAutoRead } from "../../state/useActivityAutoRead";
import type { RoundHistoryState } from "../../state/useRoundHistory";
import { useTaskActivity, type ActivityHint } from "../../state/useTaskActivity";
import { ActivityRow } from "./ActivityRow";
import { reportedError } from "./activityFacts";
import "./execution-record.css";

type Props = {
  task: TaskRecord;
  history: RoundHistoryState;
  clientRef: RefObject<HubClient | null>;
  hint?: ActivityHint | null;
  onCopyText: (label: string, text: string) => void;
  openRound: (number: number) => void;
  openActivity: (seq?: number) => void;
};

// A Task Result has no source round. Only show calls explicitly attributed to this round.
function Calls({ task, clientRef, hint, onCopyText, openActivity, round, autoExpandError = false }: Props & { round: RoundSummary; autoExpandError?: boolean }) {
  const activity = useTaskActivity({ taskId: task.id, clientRef });
  useActivityAutoRead(activity, { taskId: task.id, active: true, activityCount: task.activityCount, hint: hint ?? null });
  const [choice, setChoice] = useState<number | null>();
  const [all, setAll] = useState(false);
  const durationReferences = activityDurationReferences(activity.items, [round]);
  const calls = activity.items.filter(item => item.roundNumber === round.number && item.kind === "toolCall");
  const errors = calls.filter(reportedError);
  const choices = all || calls.length <= 4 ? calls : errors.length ? [...new Set([...errors.slice(0, 3), ...calls.slice(-1)])] : calls.slice(-3);
  // Undefined follows the default until the reader makes a choice. Null means closed.
  const expanded = choice === undefined && autoExpandError ? errors[0]?.seq : choice;
  const busy = activity.loading || activity.awaitingFirstPage || activity.loadingMore;
  return <div className="record-calls log-stream">
    {activity.error && <div role="alert">{activity.error} <button className="task-section-link" onClick={() => void activity.retry()}>Retry</button></div>}
    {busy && <p role="status">Loading activity…</p>}
    {!busy && !activity.error && !calls.length && <p>No tool calls attributed to this round in the loaded records.</p>}
    {!!calls.length && <ul className="activity-list" aria-label={`Tool calls in round ${round.number}`}>
      {choices.map(item => <ActivityRow key={item.seq} item={item} expanded={expanded === item.seq}
        durationReferenceMs={durationReferences.get(item.seq)}
        onShowContext={expanded === item.seq ? openActivity : undefined}
        onToggle={seq => setChoice(expanded === seq ? null : seq)} onCopyText={onCopyText} />)}
    </ul>}
    {choices.length < calls.length && <button type="button" className="task-section-link" onClick={() => setAll(true)}>Show all {calls.length} loaded calls</button>}
    {activity.hasMore && <button type="button" className="task-section-link" disabled={busy} onClick={() => void activity.loadMore()}>Partial activity · Load more</button>}
  </div>;
}

export function ExecutionRecord(props: Props) {
  const { task, history, openRound, openActivity } = props;
  const [choice, setChoice] = useState<number | null>();
  const [all, setAll] = useState(false);
  const rounds = history.rounds.filter(round => round.taskId === task.id).reverse();
  const busy = history.awaitingFirstPage || history.loading || history.loadingMore;
  const partial = history.hasMore || rounds.length < task.rounds.observed;
  const noOutput = !hasResult(task) && task.deliverable.artifacts.length === 0 && task.deliverable.links.length === 0;
  const newest = rounds[0];
  const previewError = choice === undefined && noOutput && !partial &&
    (newest?.toolCallCount ?? 0) > 0 && (newest?.toolErrorCount ?? 0) > 0;
  const selected = previewError ? newest?.number : choice;
  if (!task.rounds.observed && !task.activityCount) return null;
  return <section className="execution-record" aria-label="Execution record">
    <div className="record-head"><h3>Execution record</h3>
      {!!task.activityCount && <button type="button" className="task-section-link" onClick={() => openActivity()}>All activity <ArrowUpRight size={14}/></button>}
    </div>
    {history.error && <div role="alert">{history.error} <button className="task-section-link" onClick={() => void history.retry()}>Retry</button></div>}
    {busy && <p role="status">Loading rounds…</p>}
    {!busy && !history.error && !rounds.length && <p>No rounds available.</p>}
    {(all ? rounds : rounds.slice(0,3)).map(round => {
      const canRead = task.activityCount > 0 && round.toolCallCount !== 0;
      const open = selected === round.number && canRead;
      return <div key={round.number} className="record-round">
        <div className="record-line">
          <button type="button" className="record-toggle" aria-expanded={canRead ? open : undefined}
            onClick={() => {
              if (!canRead) { openRound(round.number); return; }
              setChoice(open ? null : round.number);
            }}>
            {canRead ? <ChevronRight size={14} /> : <ArrowUpRight size={14} />}
            <strong>Round {round.number}</strong>
            <time title={formatTimestamp(round.startedAtMs)}>{formatCompactDateTime(round.startedAtMs)}</time>
            <span className="record-stats">{round.toolCallCount == null ? "Calls unreported" : `${round.toolCallCount} tool ${round.toolCallCount === 1 ? "call" : "calls"}`}
              {!!round.toolErrorCount && <span> · {round.toolErrorCount} tool {round.toolErrorCount === 1 ? "error" : "errors"}</span>}</span>
          </button>
          {open && <button className="task-section-link" type="button" aria-label={`Open round ${round.number} details`} onClick={() => openRound(round.number)}>Round details <ArrowUpRight size={13}/></button>}
        </div>
        {open && <Calls {...props} round={round} autoExpandError={previewError} />}
      </div>;
    })}
    {!all && rounds.length > 3 && <button className="task-section-link" type="button" onClick={() => setAll(true)}>Show all {rounds.length} loaded rounds</button>}
    {partial && !!rounds.length && <p>{rounds.length} of {task.rounds.observed} rounds loaded　{history.hasMore && <button type="button" className="task-section-link" disabled={busy} onClick={() => { setAll(true); void history.loadMore(); }}>Load more</button>}</p>}
  </section>;
}
