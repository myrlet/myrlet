import { useEffect, useRef, useState } from "react";
import { ArrowUpRight, Check, ChevronRight, Copy } from "lucide-react";
import type { RoundSummary, TaskRecord } from "../../api/types";
import { formatDurationMs, formatTimestamp, RUN_END_OUTCOME_LABELS } from "../../format";
import { taskTiming } from "../../model/activityTiming";
import { isLiveStatus } from "../../model/taskState";
import { useTaskPresentation } from "../../state/TaskCardFacts";
import { useRoundDetail } from "../../state/useRoundHistory";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { DetailSection } from "./DetailSection";
import { MarkdownText } from "./MarkdownText";
import { QueueDiagnostic } from "./QueueDiagnostic";
import { ResultAndArtifacts } from "./ResultAndArtifacts";
import { BlockerDiagnostic, CancellationDiagnostic } from "./TaskDiagnostics";
import { hasTaskInstructions, TaskInstructions } from "./TaskInstructions";
import { KeyValueList, SurfaceCard, type KeyValueItem } from "../../shared/ui/SurfaceCard";

interface Props {
  task: TaskRecord;
  hub: WorkspaceHub;
  active: boolean;
  hasOutput: boolean;
  rounds?: readonly RoundSummary[];
  onCopyText: (label: string, text: string) => void;
  onSelect: (id: string) => void;
  onInspectWorkers: () => void;
  openActivity: (round?: number) => void;
}

/** Only a settled round can supply a fallback. Never label it a task deliverable. */
export function TaskOverview({ task, hub, active, hasOutput, rounds, onCopyText, onSelect, onInspectWorkers, openActivity }: Props) {
  const { clientRef } = hub;
  const m = useTaskPresentation(task);
  const [copiedSession, setCopiedSession] = useState(false);
  const copyTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => clearTimeout(copyTimer.current), []);

  const draft = task.status === "draft";
  const held = task.status === "held" && task.blockedBy.length > 0;
  const queued = task.status === "queued" && !!clientRef.current;
  const instructions = draft || hasTaskInstructions(task);
  const latest = !hasOutput && !draft && !held && !queued ? task.rounds.settled : 0;
  const { detail, loading, error, retry } = useRoundDetail({
    taskId: task.id, number: latest || null, clientRef, active: active && latest > 0,
    revision: task.rounds.settled,
  });
  const result = detail?.endedAtMs != null && detail.result?.trim() ? detail.result : null;
  const waiting = loading || (!!latest && !!clientRef.current && !detail);
  const empty = task.status === "running" || task.status === "starting" ? "No deliverables yet." : "No deliverables recorded.";
  const prompt = <TaskInstructions task={task} onCopyText={onCopyText} />;

  // Scheme A: horizontal 3-column Bento telemetry in Overview (replaces cramped left-rail stack).
  const live = task.kind === "execution" ? isLiveStatus(task.status) : false;
  const connected = hub.connection === "connected";
  const online = task.workerOnline && m.worker.online !== false;
  const controllable = connected && online && task.controlAvailable;
  const timing = rounds && taskTiming(task, rounds, m.nowMs);

  const timingRows = [
    live && online ? { label: "Live control", value: controllable ? "Available" : "Unconfirmed" } : null,
    timing?.queue != null && timing.queue > 0 ? { label: "Before claim", value: formatDurationMs(timing.queue)! } : null,
    timing?.wait != null ? { label: "Idle", value: formatDurationMs(timing.wait)! } : null,
    timing?.tools != null ? { label: "Tool time (sum)", value: formatDurationMs(timing.tools)! } : null,
    task.rounds.observed > 0
      ? {
          label: "Rounds",
          value: `${task.rounds.observed} observed${task.rounds.settled > 0 && task.rounds.settled < task.rounds.observed ? ` (${task.rounds.settled} settled)` : ""}`,
        }
      : null,
  ].filter((row): row is { label: string; value: string } => row !== null);

  const events = [
    ["Claimed", task.claimedAtMs],
    ["Started", task.run?.startedAtMs],
    ["Ended", task.run?.endedAtMs],
    ["Released", task.claimReleasedAtMs],
  ] as const;
  const times = events.flatMap(([label, ms]) => (ms == null ? [] : [{ label, stamp: formatTimestamp(ms) }]));
  const sameDate = times.length > 1 && times.every(({ stamp }) => stamp.slice(0, 10) === times[0].stamp.slice(0, 10))
    ? times[0].stamp.slice(0, 10)
    : null;
  const session = task.run?.sessionId ?? null;
  const hasRunCard = times.length > 0 || !!task.run?.endOutcome || !!session;

  const routingRows = [
    task.task.execution?.preferredModel ? { label: "Preferred model", value: task.task.execution.preferredModel, mono: true } : null,
    m.timeout ? { label: "Timeout", value: m.timeout } : null,
    m.requiredCapabilities.length ? { label: "Capabilities", value: m.requiredCapabilities.join(", ") } : null,
    task.activityCount > 0
      ? { label: "Activity", value: `${task.activityCount} captured Activity ${task.activityCount === 1 ? "event" : "events"}` }
      : null,
  ].filter((row): row is { label: string; value: string; mono?: boolean } => row !== null);

  const showBento = task.kind === "execution" && (timingRows.length > 0 || hasRunCard || routingRows.length > 0);
  const bentoSummaryTags = [
    timingRows.length > 0 && "Timing",
    hasRunCard && "Run & Session",
    routingRows.length > 0 && "Routing",
  ].filter(Boolean).join(", ");

  return (
    <div className="bench-column mx-auto flex min-h-full w-full flex-col gap-6 px-4 py-6 md:px-8">
      {held && <BlockerDiagnostic task={task} snapshots={hub.tasks} tree={hub.selectedTree}
        onSelect={onSelect} connected={hub.connection === "connected"} />}
      {queued && <QueueDiagnostic task={task} hub={hub} onInspect={onInspectWorkers} />}
      {task.status === "cancelled" && <CancellationDiagnostic task={task} />}
      {hasOutput ? <ResultAndArtifacts task={task} clientRef={clientRef} onCopyText={onCopyText} />
        : !draft && !held && !queued && (
          error ? <p role="alert">{error} <button className="task-section-link" onClick={retry}>Retry</button></p>
            : result ? <DetailSection title={`Round ${latest} output`} actions={
              <button className="task-section-link" onClick={() => openActivity(latest)}>View round <ArrowUpRight size={14} /></button>
            }>
              <MarkdownText markdown={result} onCopyText={onCopyText} />
            </DetailSection> : (
              <p className="text-muted" role="status">{waiting ? "Loading round output…" : empty}</p>
            )
        )}

      {showBento && (
        <section className="overview-bento-wrap" aria-label="Execution details">
          <details className="overview-bento-details" open={!hasOutput}>
            <summary className="overview-bento-summary">
              <span className="overview-bento-title">
                <ChevronRight size={14} aria-hidden />
                <span>Execution details</span>
                {bentoSummaryTags && <span className="overview-bento-subtitle">· {bentoSummaryTags}</span>}
              </span>
              {task.activityCount > 0 && (
                <button
                  type="button"
                  className="task-section-link"
                  onClick={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                    openActivity();
                  }}
                >
                  All activity <ArrowUpRight size={14} aria-hidden />
                </button>
              )}
            </summary>
            <div className="overview-bento-grid">
              {timingRows.length > 0 && (
                <SurfaceCard label="Activity summary" title="Timing & Control">
                  <KeyValueList items={timingRows} />
                </SurfaceCard>
              )}
              {hasRunCard && (
                <SurfaceCard
                  label="Run details"
                  title={<>Run{sameDate && <span className="tabular"> · {sameDate}</span>}</>}
                >
                  <KeyValueList
                    items={[
                      ...times.map(({ label, stamp }): KeyValueItem => ({
                        label,
                        value: sameDate ? stamp.slice(11) : stamp,
                        title: stamp,
                      })),
                      ...(task.run?.endOutcome
                        ? [{ label: "Last harness turn", value: RUN_END_OUTCOME_LABELS[task.run.endOutcome] }]
                        : []),
                      ...(session
                        ? [{
                            label: "Session",
                            className: "overview-bento-session",
                            value: (
                              <button
                                type="button"
                                className="bench-copy overview-session-copy mono"
                                aria-label="Copy harness session ID"
                                title={session}
                                onClick={() => {
                                  onCopyText("Harness session ID", session);
                                  setCopiedSession(true);
                                  clearTimeout(copyTimer.current);
                                  copyTimer.current = window.setTimeout(() => setCopiedSession(false), 1400);
                                }}
                              >
                                <span className="truncate">{session}</span>
                                {copiedSession ? <Check size={12} aria-hidden /> : <Copy size={12} aria-hidden />}
                              </button>
                            ),
                          }]
                        : []),
                    ]}
                  />
                </SurfaceCard>
              )}
              {routingRows.length > 0 && (
                <SurfaceCard label="Routing" title="Routing">
                  <KeyValueList items={routingRows} />
                </SurfaceCard>
              )}
            </div>
          </details>
        </section>
      )}

      {!showBento && !hasOutput && !draft && !held && !queued && task.activityCount > 0 && (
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
