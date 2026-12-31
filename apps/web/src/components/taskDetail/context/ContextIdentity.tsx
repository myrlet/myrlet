import { CalendarClock, ChevronDown, Copy, Monitor } from "lucide-react";
import type { ReactNode } from "react";
import type { ExecutorKind, TaskRecord } from "../../../api/types";
import type { TaskPresentation } from "../../../model/taskPresentation";
import { formatTimestamp } from "../../../format";
import { TaskStatusBadge } from "../../StatusBadge";
import { PriorityMark } from "../../TaskCard";
import { WorkerMark } from "../../workers/WorkerMark";
import { ModelGlyph } from "../../workers/ModelGlyph";
import { HarnessGlyph, harnessName } from "../../workers/WorkerInventory";
import { Tooltip } from "../../../shared/ui/Tooltip";

interface ContextIdentityProps {
  readonly task: TaskRecord;
  readonly presentation: TaskPresentation;
  readonly connected: boolean;
  readonly online: boolean;
  readonly live: boolean;
  readonly compact: boolean;
  readonly expanded: boolean;
  readonly onToggleExpanded: () => void;
  readonly executor: ExecutorKind | null | undefined;
  readonly preferredHarness: boolean;
  readonly runModel: string | null | undefined;
  readonly slot: string | null;
  readonly roleTag: string | null;
  readonly handle: string | null;
  readonly sessionId: string | null;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onSelect: (id: string) => void;
}

/** Task title, status facts and worker/harness identity in the context header. */
export function ContextIdentity({
  task,
  presentation: m,
  connected,
  online,
  live,
  compact,
  expanded,
  onToggleExpanded,
  executor,
  preferredHarness,
  runModel,
  slot,
  roleTag,
  handle,
  sessionId,
  onCopyText,
  onSelect,
}: ContextIdentityProps) {
  const assigned = m.worker.kind === "assigned" && m.worker.workerId;
  const showWorker = !(task.status === "draft" && m.worker.kind === "unclaimed");
  const harness = executor ? `${preferredHarness ? "Preferred harness" : "Harness"} · ${harnessName(executor)}` : undefined;
  const harnessIcon = executor && (
    <span className="context-harness" role="img" aria-label={harness}>
      <HarnessGlyph kind={executor} />
    </span>
  );
  let identity: ReactNode = null;
  if (showWorker || executor || compact) {
    identity = (
      <div className="context-identity">
        {assigned ? <WorkerMark id={assigned} label={m.worker.label} osFamily={m.worker.osFamily} /> : showWorker && <Monitor size={16} aria-hidden />}
        <div className="context-agent">
          {showWorker && (
            <div className="context-worker" title={m.worker.title}>
              <span className="truncate">
                {m.worker.kind === "preferred" && "Preferred "}{m.worker.label}
              </span>
              {slot && <span>{slot}</span>}
            </div>
          )}
          {(executor || runModel) && (
            <div
              className="context-model"
              role="group"
              aria-label={[
                executor && `${preferredHarness ? "Preferred " : ""}${harnessName(executor)} harness`,
                runModel && `Model ${runModel}`,
              ].filter(Boolean).join(" · ")}
            >
              {executor && harness && (
                <Tooltip label={harness}>
                  <button type="button" className="context-engine" aria-label={harness}>
                    {harnessIcon}
                  </button>
                </Tooltip>
              )}
              {runModel && (
                <Tooltip label={`Model · ${runModel}`}>
                  <button type="button" className="context-engine" aria-label={`Model · ${runModel}`}>
                    <ModelGlyph model={runModel} showTitle={false} />
                  </button>
                </Tooltip>
              )}
            </div>
          )}
        </div>
        {compact && (
          <button type="button" className="bench-copy context-toggle" aria-label="Task details" aria-expanded={expanded}
            onClick={onToggleExpanded}>
            Details <ChevronDown size={13} aria-hidden />
          </button>
        )}
      </div>
    );
  }

  return (
    <>
      <h2 title={m.title}>{m.title}</h2>
      <div className="bench-facts">
        <TaskStatusBadge state={m.status} />
        {task.status === "finished" && task.run?.endOutcome === "failed" &&
          <span className="text-(color:--status-failed-fg)">Failed run</span>}
        <PriorityMark priority={m.priority} />
        {task.task.sourceTaskId && <button type="button" className="bench-copy" onClick={() => onSelect(task.task.sourceTaskId!)} title={task.task.sourceTaskId}>
          Retry of #{task.task.sourceTaskId.slice(-6)}
        </button>}
        {handle && (
          <button
            type="button"
            className="hub-pill hub-pill-accent mono"
            title={`Copy @${handle}`}
            onClick={() => onCopyText("Task handle", `@${handle}`)}
          >
            @{handle}
          </button>
        )}
        {roleTag && (
          <span className="hub-pill mono" title={`Created from Role blueprint · ${roleTag}`}>
            role:{roleTag}
          </span>
        )}
        <span title={`Updated ${formatTimestamp(m.updatedAtMs)}`}><span className="visually-hidden">Updated </span>{m.relativeTime}</span>
        {m.archived && <span>Archived</span>}
        <button
          className="bench-copy context-id mono"
          type="button"
          aria-label="Copy Task ID"
          title={task.id}
          onClick={() => onCopyText("Task ID", task.id)}
        >
          #{task.id.slice(-6)} <Copy size={12} aria-hidden />
        </button>
      </div>
      {live && connected && !online && <p className="context-stale">Worker offline · Last seen {m.statusLabel.toLowerCase()}</p>}
      {!connected && <p role="status">Reconnecting · Last known task data</p>}
      {identity}
      {sessionId && (
        <div className="context-session-row">
          <span className="context-session-label">Session</span>
          <button
            type="button"
            className="bench-copy context-session-copy mono"
            aria-label="Copy harness session ID"
            title={sessionId}
            onClick={() => onCopyText("Harness session ID", sessionId)}
          >
            <span className="truncate">{sessionId}</span>
            <Copy size={11} aria-hidden />
          </button>
        </div>
      )}
      {task.status === "draft" && (
        <div className="draft-timing flex flex-wrap items-center justify-between gap-2">
          <span className="inline-flex items-center gap-1.5">
            <CalendarClock size={15} aria-hidden />
            Manual trigger
          </span>
          <button
            type="button"
            className="bench-copy mono"
            title={`myrlet update task:${task.id} --status queued`}
            onClick={() => onCopyText("Enqueue command", `myrlet update task:${task.id} --status queued`)}
          >
            <Copy size={11} aria-hidden /> Copy CLI
          </button>
        </div>
      )}
    </>
  );
}
