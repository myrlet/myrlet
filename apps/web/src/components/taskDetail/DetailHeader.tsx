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
import { Braces, Check, Ellipsis, Copy, Maximize2, Minimize2, X } from "lucide-react";

import type { TaskRecord, TaskTreeResponse, TaskStatus } from "../../api/types";
import { TaskStatusBadge } from "../StatusBadge";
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
}

interface CliCommand {
  readonly key: string;
  readonly label: string;
  readonly ariaLabel: string;
  readonly command: string;
  readonly title: string;
}

/**
 * The CLI verb that fits the Task's state. Every entry only copies text: the Web
 * UI is a reader, so this row never cancels, releases, finishes, or retries a
 * Task itself.
 *
 * Dependency release is an edit (`myrlet tasks update ... --depends-on ...`), and
 * that flag always takes at least one sibling ID; `--dependencies ''` does not
 * exist. A `held` Task therefore offers Cancel plus an explicit "Inspect in CLI"
 * hint that copies `myrlet tasks show` instead of pretending to release.
 */
function cliCommands(taskId: string, status: TaskStatus): CliCommand[] {
  const short = shortId(taskId);
  const cancel: CliCommand = {
    key: "cancel",
    label: "Cancel",
    ariaLabel: `Copy cancel command for ${short}`,
    command: `myrlet tasks cancel ${taskId}`,
    title: "Copy the CLI command that cancels this Task; nothing is written from here",
  };

  switch (status) {
    case "queued":
    case "dispatched":
      return [cancel];
    case "held":
      return [
        cancel,
        {
          key: "inspect",
          label: "Inspect in CLI",
          ariaLabel: `Copy inspect command for ${short}`,
          command: `myrlet tasks show ${taskId}`,
          title:
            "Releasing a dependency is an edit; copy the CLI command that inspects this Task instead",
        },
      ];
    case "cancelled":
    case "finished":
      return [
        {
          key: "retry",
          label: "Retry",
          ariaLabel: `Copy retry command for ${short}`,
          command: `myrlet tasks retry ${taskId}`,
          title: "Copy the CLI command that repeats this Task as a new one",
        },
      ];
  }
}

/** Secondary task utilities, with the primary view and close controls alongside. */
function TaskTools({ task, onLocate, onCopyText, onToggleJson, jsonMode }: {
  task: TaskRecord;
  onLocate?: (id: string) => void;
  onCopyText: LoadedDetailHeaderProps["onCopyText"];
  onToggleJson: () => void;
  jsonMode: boolean;
}) {
  const menu = useRef<HTMLDetailsElement>(null);
  useEffect(() => {
    const dismiss = (event: PointerEvent) => {
      if (menu.current?.open && !menu.current.contains(event.target as Node)) menu.current.open = false;
    };
    document.addEventListener("pointerdown", dismiss);
    return () => document.removeEventListener("pointerdown", dismiss);
  }, []);
  return (
    <details className="detail-cli-menu" ref={menu} onKeyDown={event => {
      if (event.key === "Escape" && menu.current?.open) {
        event.stopPropagation();
        menu.current.open = false;
        menu.current.querySelector("summary")?.focus();
      }
    }}>
      <summary className="icon-button detail-tools-trigger" aria-label="任务工具" title="任务工具"><Ellipsis size={16} /></summary>
      <div className="detail-cli-menu-list" role="group" aria-label="任务工具" onClick={() => {
        if (menu.current) menu.current.open = false;
      }}>
        {onLocate && <button className="detail-cli-menu-item" type="button" onClick={() => onLocate(task.id)}>在列表中定位</button>}
        {!jsonMode && <button className="detail-cli-menu-item" type="button" onClick={onToggleJson} aria-label="Show Task JSON">
          <Braces size={13} /> 查看任务 JSON
        </button>}
        {cliCommands(task.id, task.status).map(entry => (
          <button key={entry.key} className="detail-cli-menu-item" type="button" aria-label={entry.ariaLabel} title={entry.title}
            onClick={() => onCopyText("CLI command", entry.command)}>复制 {entry.label} 命令</button>
        ))}
      </div>
    </details>
  );
}

/** Header for the authoritative Task record. */
export function LoadedDetailHeader({
  task,
  tree,
  loading,
  copyId,
  onCopyText,
  onSelectTask,
  onClose,
  jsonMode,
  onToggleJson,
  expanded,
  onToggleExpanded,
  returnTask = null,
  onReturnTask,
  onLocateInList,
}: LoadedDetailHeaderProps) {
  const ancestry = useMemo(() => buildAncestry(task, tree), [task, tree]);
  const { id: taskId, status } = task;
  const ExpandIcon = expanded ? Minimize2 : Maximize2;

  return (
    <header className="detail-header">
      <div className="detail-heading">
        <div className="detail-header-top">
          {returnTask === null ? null : (
            <button
              type="button"
              className="detail-return-task"
              onClick={onReturnTask}
              title={`返回 ${returnTask.title}`}
            >
              ← 返回原任务
            </button>
          )}
          {ancestry.length > 1 && <nav className="detail-breadcrumb" aria-label="Task ancestry">
            <AncestryBreadcrumb ancestry={ancestry} onSelectTask={onSelectTask} />
          </nav>}
          <div className="detail-header-actions" role="group" aria-label="Task detail view">
            {jsonMode && <button type="button" className="detail-return-peek" aria-label="Hide Task JSON" onClick={onToggleJson}>返回详情</button>}
            <TaskTools key={taskId} task={task} onCopyText={onCopyText} onLocate={onLocateInList} onToggleJson={onToggleJson} jsonMode={jsonMode} />
            {expanded ? (
              <button
                type="button"
                className="detail-return-peek"
                onClick={onToggleExpanded}
              >
                ← 返回速览
              </button>
            ) : (
              <button
                type="button"
                className="icon-button"
                aria-pressed={false}
                onClick={onToggleExpanded}
                aria-label="Expand task detail"
                title="Expand into the workbench"
              >
                <ExpandIcon size={15} strokeWidth={1.75} aria-hidden="true" />
              </button>
            )}
            <CloseButton onClose={onClose} />
          </div>
        </div>
        <h2 className="detail-title detail-title-clamp" title={task.task.title}>
          {task.task.title}
        </h2>
        <div className="detail-subtitle">
          <TaskStatusBadge status={status} />
          <CopyIdChip key={taskId} taskId={taskId} copyId={copyId} />
          {task.task.workspaceId && <span className="detail-header-workspace" title="工作区">{task.task.workspaceId}</span>}
          {loading && <span className="detail-refreshing" role="status">更新中…</span>}
        </div>
      </div>
    </header>
  );
}
