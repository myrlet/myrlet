/**
 * Task Detail headers: the pending header (Snapshot facts only, while the full
 * read loads or after it failed) and the loaded header.
 *
 * The loaded header shows task identity, ancestry when available, and view
 * controls. Secondary actions live in the task tools disclosure. Neither header decides
 * anything about the Task; they only present the facts the panel was handed,
 * and every chip only copies text — the Web UI never writes.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Archive, Braces, Check, Clock3, Copy, Maximize2, Minimize2, Server, X } from "lucide-react";

import type { TaskRecord, TaskTreeResponse, TaskStatus, WorkerRecord } from "../../api/types";
import { formatDuration, formatRelativeTime } from "../../format";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import { TaskStatusBadge } from "../StatusBadge";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { shortId } from "../../model/shortId";
import { taskDisplayTitle } from "../../model/taskDisplay";
import { buildAncestry } from "./projections";

function middleTruncateId(id: string): string {
  return id.length > 18 ? `${id.slice(0, 10)}…${id.slice(-4)}` : id;
}

/** How long the copied chip shows its confirmation check. */
const COPY_CONFIRM_MS = 1_500;

function CloseButton({ onClose }: { onClose: () => void }) {
  return (
    <button
      type="button"
      className="icon-button"
      onClick={onClose}
      aria-label="Close task detail"
      title="Close task detail"
    >
      <X size={15} aria-hidden="true" />
    </button>
  );
}

/** The Task ID, clickable to copy, with the icon morphing into a check. */
function CopyIdChip({ taskId, copyId }: { taskId: string; copyId: () => void }) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    },
    [],
  );

  const copy = useCallback(() => {
    copyId();
    setCopied(true);
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
    }
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      setCopied(false);
    }, COPY_CONFIRM_MS);
  }, [copyId]);

  return (
    <button
      type="button"
      className="detail-id-chip"
      data-copied={copied ? "true" : undefined}
      onClick={copy}
      aria-label="Copy Task ID"
      title={copied ? "Copied" : `Copy Task ID ${taskId}`}
    >
      <span className="mono detail-id-chip-text">{middleTruncateId(taskId)}</span>
      <span className="detail-id-chip-icon" aria-hidden="true">
        {copied ? <Check size={12} strokeWidth={2} /> : <Copy size={12} strokeWidth={1.75} />}
      </span>
      <span className="visually-hidden" role="status">
        {copied ? "Task ID copied" : ""}
      </span>
    </button>
  );
}

/** Ancestry links, current Task last. Non-link ancestors open their Task. */
function AncestryBreadcrumb({
  ancestry,
  onSelectTask,
}: {
  /** Root-to-current chain; one entry means a root Task. */
  ancestry: readonly TaskRecord[];
  onSelectTask: (taskId: string) => void;
}) {
  if (ancestry.length <= 1) {
    return <span className="detail-breadcrumb-current">Root Task</span>;
  }
  return (
    <>
      {ancestry.map((ancestor, index) => {
        const isLast = index === ancestry.length - 1;
        return (
          <span className="detail-breadcrumb-item" key={ancestor.id}>
            {isLast ? (
              <span className="detail-breadcrumb-current truncate" title={ancestor.id}>
                {taskDisplayTitle({ id: ancestor.id, title: ancestor.task.title })}
              </span>
            ) : (
              <>
                <button
                  type="button"
                  className="detail-breadcrumb-link truncate"
                  onClick={() => onSelectTask(ancestor.id)}
                  title={`Open ${ancestor.task.title} (${ancestor.id})`}
                >
                  {taskDisplayTitle({ id: ancestor.id, title: ancestor.task.title })}
                </button>
                <span className="detail-breadcrumb-sep" aria-hidden="true">
                  ›
                </span>
              </>
            )}
          </span>
        );
      })}
    </>
  );
}

export interface PendingDetailHeaderProps {
  /** Snapshot title, or the Task ID when the Snapshot has no row for it. */
  readonly title: string;
  readonly status: TaskStatus | null;
  readonly taskId: string;
  /** A first read is in flight. */
  readonly loading: boolean;
  readonly onClose: () => void;
}

/**
 * Header used while no full Task record exists yet. Ancestry is unknown here,
 * so it states the section rather than naming relationships it cannot see.
 */
export function PendingDetailHeader({
  title,
  status,
  taskId,
  loading,
  onClose,
}: PendingDetailHeaderProps) {
  return (
    <header className="detail-header">
      <div className="detail-heading">
        <nav className="detail-breadcrumb" aria-label="Task ancestry">
          <span className="detail-breadcrumb-current">Task</span>
        </nav>
        <h2 className="detail-title detail-title-clamp">{title}</h2>
        <div className="detail-subtitle">
          {status === null ? null : <TaskStatusBadge status={status} />}
          <span className="detail-id-short mono" title={taskId}>
            {middleTruncateId(taskId)}
          </span>
          {loading ? (
            <span className="detail-refreshing" role="status">
              Loading…
            </span>
          ) : null}
        </div>
      </div>
      <CloseButton onClose={onClose} />
    </header>
  );
}

export interface LoadedDetailHeaderProps {
  readonly task: TaskRecord;
  readonly tree: TaskTreeResponse | null;
  readonly loading: boolean;
  readonly copyId: () => void;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onSelectTask: (id: string) => void;
  readonly onClose: () => void;
  /** JSON mode replaces the body with the raw record; the toggle lives here. */
  readonly jsonMode: boolean;
  readonly onToggleJson: () => void;
  /** Workbench mode renders both columns; the toggle lives here. */
  readonly expanded: boolean;
  readonly onToggleExpanded: () => void;
  readonly returnTask?: { readonly id: string; readonly title: string } | null;
  readonly onReturnTask?: () => void;
  readonly onLocateInList?: (taskId: string) => void;
  readonly workers?: readonly WorkerRecord[];
  readonly workerOnline?: ReadonlyMap<string, boolean>;
  readonly onOpenWorker?: (workerId: string) => void;
}

/** Header for the authoritative Task record. */
export function LoadedDetailHeader({
  task,
  tree,
  loading,
  copyId,
  onSelectTask,
  onClose,
  jsonMode,
  onToggleJson,
  expanded,
  onToggleExpanded,
  returnTask = null,
  onReturnTask,
  workers = [],
  workerOnline,
  onOpenWorker,
}: LoadedDetailHeaderProps) {
  const ancestry = useMemo(() => buildAncestry(task, tree), [task, tree]);
  const { id: taskId, status } = task;
  const executorKind = task.run?.executorKind ?? task.executorKind;
  const worker =
    task.claimedWorkerId === null
      ? null
      : (workers.find((item) => item.workerId === task.claimedWorkerId) ?? null);
  const online =
    task.claimedWorkerId === null
      ? undefined
      : (workerOnline?.get(task.claimedWorkerId) ??
        (worker === null ? undefined : isWorkerOnline(worker)));
  const duration = formatDuration(task.run?.startedAtMs, task.run?.endedAtMs);
  const startedAt = task.run?.startedAtMs;
  const isLiveRunning =
    status === "dispatched" && startedAt != null && task.run?.endedAtMs == null && online !== false;
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    if (!isLiveRunning) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, [isLiveRunning, taskId]);
  const updatedText = formatRelativeTime(task.updatedAtMs);
  // Only a non-ordinary native ending gets a header fact: `completed` is not a success
  // stamp, and absence is unknown. Neither changes the Task status.
  const endOutcome = task.run?.endOutcome ?? null;
  const endOutcomeFact =
    endOutcome === "failed"
      ? "Harness failed"
      : endOutcome === "interrupted"
        ? "Harness interrupted"
        : null;

  const hasTopBar = returnTask !== null || ancestry.length > 1;

  return (
    <header className="detail-header">
      <div className="detail-heading">
        {hasTopBar ? (
          <>
            <div className="detail-header-top">
              {returnTask === null ? null : (
                <button
                  type="button"
                  className="detail-return-task"
                  onClick={onReturnTask}
                  title={`Back to ${returnTask.title}`}
                >
                  ← Back to original Task
                </button>
              )}
              {ancestry.length > 1 && (
                <nav className="detail-breadcrumb" aria-label="Task ancestry">
                  <AncestryBreadcrumb ancestry={ancestry} onSelectTask={onSelectTask} />
                </nav>
              )}
              <div className="detail-header-actions" role="group" aria-label="Task detail view">
                {onToggleExpanded ? (
                  <button
                    type="button"
                    className="icon-button"
                    aria-label={expanded ? "Collapse Focus Reader to side workbench" : "Expand to Focus Reader"}
                    title={expanded ? "Collapse to side workbench" : "Expand to Focus Reader (⤢)"}
                    onClick={onToggleExpanded}
                  >
                    {expanded ? (
                      <Minimize2 size={14} strokeWidth={1.75} aria-hidden="true" />
                    ) : (
                      <Maximize2 size={14} strokeWidth={1.75} aria-hidden="true" />
                    )}
                  </button>
                ) : null}
                <CloseButton onClose={onClose} />
              </div>
            </div>
            <h2 className="detail-title detail-title-clamp" title={task.task.title}>
              {task.task.title}
            </h2>
          </>
        ) : (
          <div className="detail-title-row">
            <h2 className="detail-title detail-title-clamp" title={task.task.title}>
              {task.task.title}
            </h2>
            <div className="detail-header-actions" role="group" aria-label="Task detail view">
              {onToggleExpanded ? (
                <button
                  type="button"
                  className="icon-button"
                  aria-label={expanded ? "Collapse Focus Reader to side workbench" : "Expand to Focus Reader"}
                  title={expanded ? "Collapse to side workbench" : "Expand to Focus Reader (⤢)"}
                  onClick={onToggleExpanded}
                >
                  {expanded ? (
                    <Minimize2 size={14} strokeWidth={1.75} aria-hidden="true" />
                  ) : (
                    <Maximize2 size={14} strokeWidth={1.75} aria-hidden="true" />
                  )}
                </button>
              ) : null}
              <CloseButton onClose={onClose} />
            </div>
          </div>
        )}
        <div className="detail-subtitle">
          <TaskStatusBadge status={status} />
          {task.archivedAtMs != null ? (
            <span
              className="detail-archived-badge"
              title={`Archived ${new Date(task.archivedAtMs).toLocaleString()} · Hub retains full record; Worker local directory cleans up 72h after archival`}
            >
              <Archive size={11} strokeWidth={1.75} aria-hidden="true" />
              <span>Archived</span>
            </span>
          ) : null}
          {task.task.spaceId ? (
            <span className="detail-header-space" title="Space">
              {task.task.spaceId}
            </span>
          ) : null}
          {executorKind !== null ? (
            <span className="detail-header-fact" title="Executor">
              <HarnessGlyph kind={executorKind} />
              <span>{harnessName(executorKind)}</span>
            </span>
          ) : null}
          {endOutcomeFact === null ? null : (
            <span
              className="detail-header-fact detail-header-outcome"
              data-tone={endOutcome}
              title="How the Harness's final native turn ended; not a Task success verdict"
            >
              <span>{endOutcomeFact}</span>
            </span>
          )}
          {task.claimedWorkerId !== null ? (
            <span
              className="detail-header-fact"
              title={
                worker === null
                  ? task.claimedWorkerId
                  : `${workerLabel(worker)} · ${online ? "online" : "offline"}${task.slotId ? ` · ${task.slotId}` : ""}`
              }
            >
              <Server size={11} strokeWidth={1.75} aria-hidden="true" />
              {worker !== null && onOpenWorker ? (
                <button
                  type="button"
                  className="detail-header-worker-btn"
                  onClick={() => onOpenWorker(worker.workerId)}
                >
                  {workerLabel(worker)}
                </button>
              ) : (
                <span>{worker ? workerLabel(worker) : shortId(task.claimedWorkerId)}</span>
              )}
            </span>
          ) : null}
          {duration !== "—" || startedAt != null ? (
            <span
              className="detail-header-fact tabular"
              title={duration === "—" ? "Execution start time" : "Execution duration"}
            >
              <Clock3 size={11} strokeWidth={1.75} aria-hidden="true" />
              <span>
                {duration === "—" && startedAt != null
                  ? isLiveRunning
                    ? `Running ${formatDuration(startedAt, nowMs)}`
                    : `Started ${new Date(startedAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}`
                  : duration}
              </span>
            </span>
          ) : null}
          <span
            className="detail-header-fact detail-header-updated tabular"
            title={`Updated ${new Date(task.updatedAtMs).toLocaleString()}`}
          >
            {updatedText}
          </span>
          {loading && <span className="detail-refreshing" role="status">Updating…</span>}

          <span className="detail-header-inline-tools" role="group" aria-label="Task tools">
            <CopyIdChip key={taskId} taskId={taskId} copyId={copyId} />
            <button
              type="button"
              className="detail-header-tool-btn"
              data-active={jsonMode ? "true" : undefined}
              aria-label={jsonMode ? "Hide Task JSON" : "Show Task JSON"}
              title={jsonMode ? "Back to Task details" : "View raw Task JSON"}
              onClick={onToggleJson}
            >
              <Braces size={12} strokeWidth={1.75} aria-hidden="true" />
              <span>{jsonMode ? "Details" : "JSON"}</span>
            </button>
          </span>
        </div>
      </div>
    </header>
  );
}
