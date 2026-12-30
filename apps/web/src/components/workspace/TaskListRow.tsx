import { memo } from "react";
import { ArrowUpRight, CalendarClock, ChevronRight } from "lucide-react";
import { formatCount, formatDuration, formatRelativeTime } from "../../format";
import { liveActiveMs } from "../../model/dispatch";
import { shortId } from "../../model/shortId";
import { isTaskArchived } from "../../model/taskFilters";
import type { TaskPresentation } from "../../model/taskPresentation";
import type { TreeRow } from "../../model/taskTree";
import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { useTaskClock } from "../../state/TaskClockContext";
import { TaskStatusBadge } from "../StatusBadge";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { WorkerMark } from "../workers/WorkerMark";

function LiveRowDuration({ task, fallback }: { task: TreeRow["task"]; fallback: string }) {
  const { observations } = useDispatchFacts();
  const nowMs = useTaskClock();
  const active = liveActiveMs(task, observations.get(task.id), nowMs);
  return <span className="list-panel-slot-duration">{active ? formatDuration(0, active) : fallback}</span>;
}

function LiveRowTime({ updatedAtMs }: { updatedAtMs: number }) {
  const nowMs = useTaskClock();
  return <span className="list-panel-slot-time">{formatRelativeTime(updatedAtMs, nowMs)}</span>;
}

export const TaskListRow = memo(function TaskListRow({
  row, model, treeId, selected, filterActive, query, hasPr, showDetail, onFocus, onOpen, onToggleExpand,
}: {
  row: TreeRow;
  model: TaskPresentation;
  treeId: string;
  selected: boolean;
  filterActive: boolean;
  query: string;
  hasPr: boolean;
  showDetail: boolean;
  onFocus: (id: string) => void;
  onOpen: (id: string) => void;
  onToggleExpand: (id: string) => void;
}) {
  const { observeCard } = useTaskCardFacts();
  const searching = !!query;
  const { completedSteps, knownSteps } = model.progress;
  const progress = knownSteps > 0 ? `${formatCount(completedSteps)}/${formatCount(knownSteps)}` : null;
  const done = model.status === "finished" || (model.status === "idle" && completedSteps === knownSteps);
  const { executorKind } = model;
  const linked = model.links.find(link => link.kind === "github_pr");
  const harness = executorKind && `${model.executorPreferred ? "Preferred harness" : "Harness"} · ${harnessName(executorKind)}`;
  const workerName = model.routingPending
    ? ""
    : model.worker.kind === "preferred"
      ? `Pref ${model.worker.label}`
      : model.worker.label;
  const indent = searching ? 0 : Math.min(row.depth, 5);
  const isArchived = isTaskArchived(row.task);
  const focusRow = (): void => {
    onFocus(row.id);
    onOpen(row.id);
  };
  return (
    <li role="none">
      <div
        ref={isArchived ? undefined : observeCard}
        id={`${treeId}-row-${row.id}`}
        role="treeitem"
        aria-selected={selected}
        aria-level={searching ? 1 : row.depth + 1}
        aria-expanded={!searching && !filterActive && row.hasChildren ? row.expanded : undefined}
        data-task-id={row.id}
        data-selected={selected ? "true" : undefined}
        data-muted={filterActive && !row.matchesFilter ? "true" : undefined}
        data-archived={isArchived ? "true" : undefined}
        className="list-panel-row"
        tabIndex={selected ? 0 : -1}
        onFocus={() => onFocus(row.id)}
        onClick={focusRow}
      >
        <span className="list-panel-task-cell" style={{ paddingInlineStart: indent ? `calc(${indent} * var(--space-3))` : 0 }}>
          {!searching && !filterActive && row.hasChildren ? (
            <button
              type="button"
              className="list-panel-expand"
              aria-expanded={row.expanded}
              aria-label={row.expanded ? "Collapse subtasks" : "Expand subtasks"}
              onClick={(event) => {
                event.stopPropagation();
                onToggleExpand(row.id);
              }}
            >
              <ChevronRight
                size={12}
                className="list-panel-chevron"
                data-expanded={row.expanded ? "true" : undefined}
                aria-hidden="true"
              />
            </button>
          ) : (
            <span className="list-panel-expand-spacer" data-child={indent > 0 || undefined} aria-hidden="true" />
          )}
          <span className="list-panel-identity flex-1">
            <span className="list-panel-row-title" title={`${row.title} (${shortId(row.id)})`}>{row.title}</span>
            {searching && (
              <span className="list-panel-task-origin mono truncate" title={`${row.id} · ${model.spaceId}`}>
                #{row.id.slice(-6)} · {model.spaceId}
              </span>
            )}
            {searching && model.handle && `@${model.handle}`.toLowerCase().includes(query) && (
              <span className="list-panel-handle mono truncate">@{model.handle}</span>
            )}
          </span>
          {isArchived ? (
            <span
              className="list-panel-archived-tag"
              title={`Archived ${new Date(row.task.archivedAtMs!).toLocaleString()}`}
            >
              Archived
            </span>
          ) : null}
        </span>
        <span className="list-panel-row-meta tabular">
          <TaskStatusBadge state={row.status} />
          {model.status === "draft" ? (
            <span className="list-panel-schedule" title={model.signal.ariaText}>
              <CalendarClock size={13} aria-hidden /><span className="truncate">{model.signal.text}</span>
            </span>
          ) : <>
            {(!searching || workerName || executorKind) && <span className="list-panel-slot-worker" title={[workerName, harness].filter(Boolean).join(" · ")}>
              {executorKind && harness && (
                <span className="worker-harness-pill-icon" data-kind={executorKind} role="img" aria-label={harness}>
                  <HarnessGlyph kind={executorKind} />
                </span>
              )}
              {row.task.claimedWorkerId && <WorkerMark id={row.task.claimedWorkerId} label={model.worker.label} osFamily={model.worker.osFamily} />}
              <span className="truncate">{workerName || (searching ? "" : "—")}</span>
            </span>}
            {(!searching || progress) && <span className="list-panel-slot-steps justify-end whitespace-nowrap" title={model.progress.ariaText}>
              {progress ? <>
                <i className={`list-step-bar${done ? " list-step-bar-done" : ""}`} aria-hidden>
                  <b style={{ width: `${Math.min(100, completedSteps / knownSteps * 100)}%` }} />
                </i>
                <span>{progress}</span>
                <span className="visually-hidden"> steps</span>
              </> : "—"}
            </span>}
            {(!searching ? hasPr : !!linked) && <span className="list-panel-pr" data-empty={!linked || undefined}>{linked ? <a href={linked.url} title={linked.fullLabel}
              aria-label={`Open PR ${linked.fullLabel}`} target="_blank" rel="noopener noreferrer"
              onClick={event => event.stopPropagation()}>{linked.shortLabel.replace(/^PR /, "")}</a> : "—"}</span>}
            {!searching && <LiveRowDuration task={row.task} fallback={model.activeTime} />}
          </>}
          <LiveRowTime updatedAtMs={model.updatedAtMs} />
          {showDetail ? (
            <button
              type="button"
              className="list-panel-detail-btn"
              title="Open Task detail (Enter)"
              aria-label={`Open detail for ${row.title}`}
              onClick={(event) => {
                event.stopPropagation();
                focusRow();
              }}
            >
              <ArrowUpRight size={13} strokeWidth={1.75} aria-hidden="true" />
            </button>
          ) : null}
        </span>
      </div>
    </li>
  );
});
