import { ArrowUpRight, ChevronRight } from "lucide-react";
import type { RoundSummary, TaskRecord } from "../../api/types";
import { hasTaskInstructions, TaskInstructions } from "./TaskInstructions";
import { RoundComparison } from "./RoundComparison";
import { ResultAndArtifacts } from "./ResultAndArtifacts";
import { MarkdownText } from "./MarkdownText";
import { DetailSection } from "./DetailSection";
import { BlockerDiagnostic, CancellationDiagnostic } from "./TaskDiagnostics";
import { QueueDiagnostic } from "./QueueDiagnostic";
import { useRoundDetail } from "../../state/useRoundHistory";
import type { WorkspaceHub } from "../../state/workspaceHub";

export function TaskOverview({ task, hub, active, hasOutput, rounds = [], onCopyText, onSelect, onInspectWorkers, openActivity }: {
  task: TaskRecord;
  hub: WorkspaceHub;
  active: boolean;
  hasOutput: boolean;
  rounds?: readonly RoundSummary[];
  onCopyText: (label: string, text: string) => void;
  onSelect: (id: string) => void;
  onInspectWorkers: () => void;
  openActivity: (round?: number) => void;
}) {
  const { clientRef } = hub;
  const draft = task.status === "draft";
  const held = task.status === "held" && task.blockedBy.length > 0;
  const queued = task.status === "queued" && !!clientRef.current;
  const latest = !hasOutput && task.rounds.settled > 0 ? task.rounds.observed : null;
  const latestRound = latest != null ? rounds.find(r => r.number === latest) : undefined;
  const settled = latest != null && !!clientRef.current && task.rounds.current !== latest && (latestRound ? latestRound.hasResult : true);
  const { detail, loading, error, retry } = useRoundDetail({
    taskId: task.id,
    number: settled ? latest : null,
    clientRef,
    active: active && !!settled,
    revision: task.updatedAtMs,
  });
  const result = detail?.result?.trim() ? detail.result : null;
  const waiting = !!settled && !result && !error && (loading || detail == null);
  const instructions = hasTaskInstructions(task);
  const prompt = <TaskInstructions task={task} onCopyText={onCopyText} />;
  const empty = task.status === "cancelled"
    ? "Cancelled before a deliverable was captured."
    : task.status === "failed"
      ? "Failed without a captured deliverable."
      : task.status === "finished"
        ? "No deliverable was captured."
        : task.status === "held" && task.blockedBy.length === 0
          ? "Held · waiting for external release."
          : "No deliverable captured yet.";

  return (
    <div className="bench-column mx-auto flex min-h-full w-full flex-col gap-6 px-4 py-6 md:px-8">
      {held && <BlockerDiagnostic task={task} snapshots={hub.tasks} tree={hub.selectedTree}
        onSelect={onSelect} connected={hub.connection === "connected"} />}
      {queued && <QueueDiagnostic task={task} hub={hub} onInspect={onInspectWorkers} />}
      {task.status === "cancelled" && <CancellationDiagnostic task={task} />}
      {task.status === "failed" && (
        <div className="alert alert-error flex flex-wrap items-center justify-between gap-2" role="alert">
          <span>This run failed.{task.run?.endOutcome ? ` Outcome: ${task.run.endOutcome}.` : ""}</span>
          {task.activityCount > 0 && (
            <button type="button" className="bench-copy" onClick={() => openActivity(task.rounds.observed || undefined)}>
              Inspect errors <ArrowUpRight size={13} aria-hidden />
            </button>
          )}
        </div>
      )}
      {hasOutput ? <ResultAndArtifacts task={task} clientRef={clientRef} onCopyText={onCopyText} />
        : !draft && !held && !queued && (
          error ? <p role="alert">{error} <button className="task-section-link" onClick={retry}>Retry</button></p>
            : result ? <DetailSection className="round-result" title={`Round ${latest} result`} actions={
              <button className="task-section-link" onClick={() => openActivity(latest ?? undefined)}>View round <ArrowUpRight size={14} /></button>
            }>
              <MarkdownText markdown={result} onCopyText={onCopyText} />
            </DetailSection> : (
              <p className="text-muted" role="status">{waiting ? "Loading round result…" : empty}</p>
            )
        )}

      {rounds.length >= 2 && <RoundComparison key={`rounds:${task.id}`} rounds={rounds} task={task} open={openActivity}
        autoExpand={!hasOutput && !result && !waiting && !error && !draft && !held && !queued &&
          task.status !== "cancelled" && task.status !== "failed"} />}

      {!hasOutput && !draft && !held && !queued && task.activityCount > 0 && (
        <button className="task-section-link self-start" onClick={() => openActivity()}>
          All activity <ArrowUpRight size={14} aria-hidden />
        </button>
      )}

      {draft ? prompt : instructions && (
        <details className="overview-instructions" key={task.id} open={!hasOutput && !held && !queued && !task.activityCount && !result && !waiting}>
          <summary><ChevronRight size={14} aria-hidden />Instructions</summary>
          {prompt}
        </details>
      )}
    </div>
  );
}
