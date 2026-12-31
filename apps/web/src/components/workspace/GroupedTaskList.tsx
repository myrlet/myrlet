import "./grouped-tasks.css";
import { lazy, memo, startTransition, Suspense, useCallback, useDeferredValue, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { ChevronRight, GanttChart, Search, Shield, X } from "lucide-react";
import type { SnapshotTaskSummary, TokenUsage, WorkerRecord } from "../../api/types";
import { formatCompactDateTime, formatCount, formatDuration, formatTimestamp, slotLabel, TASK_STATUS_META } from "../../format";
import { liveActiveMs } from "../../model/dispatch";
import { formatActiveTime } from "../../model/taskRounds";
import { groupedTasks } from "../../model/groupedTasks";
import { workerPresentation } from "../../model/taskRouting";
import { taskSalience } from "../../model/taskSalience";
import { holdsClaim } from "../../model/taskState";
import { tokenCount } from "../../model/triage";
import { LIST_GROUPS, type ListGroup } from "../../model/workspaceMode";
import { Button } from "../../shared/ui/Button";
import { GlidingPill } from "../../shared/ui/GlidingPill";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { useDispatchSelector } from "../../state/DispatchContext";
import { useTaskClock } from "../../state/TaskClockContext";
import { useCardFactsSelector, useObserveCard, useTaskCardFact } from "../../state/TaskCardFacts";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { AtlasEmptyBoard } from "../atlas/AtlasChrome";
import { TaskCardStatus, TaskStatusIcon } from "../StatusBadge";
import { WorkerMark } from "../workers/WorkerMark";

const Slots = lazy(() => import("../workers/ByWorkerCanvas").then(module => ({ default: module.ByWorkerCanvas })));
const labels = { worker: "Worker", role: "Role", status: "Status" };

function formatCompactTokens(total: number): string {
  if (total >= 1_000_000) {
    const m = total / 1_000_000;
    return `${m >= 100 ? Math.round(m) : m.toFixed(1)}M`;
  }
  if (total >= 1_000) {
    const k = total / 1_000;
    return `${k >= 100 ? Math.round(k) : k.toFixed(1)}K`;
  }
  return formatCount(total);
}

function tokenTitle(usage: TokenUsage | null | undefined): string | undefined {
  if (!usage) return undefined;
  const parts: string[] = [];
  if (usage.inputTokens != null) parts.push(`In ${formatCount(usage.inputTokens)}`);
  if (usage.cacheReadTokens != null && usage.cacheReadTokens > 0) parts.push(`Cache ${formatCount(usage.cacheReadTokens)}`);
  if (usage.outputTokens != null) parts.push(`Out ${formatCount(usage.outputTokens)}`);
  return parts.length ? parts.join(" · ") : undefined;
}

function compactModelLabel(model: string): string {
  const trimmed = model.trim();
  const slash = trimmed.lastIndexOf("/");
  return slash >= 0 && slash < trimmed.length - 1 ? trimmed.slice(slash + 1) : trimmed;
}

function ProgressCell({ task }: { task: SnapshotTaskSummary }) {
  const { completedSteps, knownSteps } = task.rounds;
  if (knownSteps > 0) {
    const pct = Math.max(0, Math.min(100, Math.round((completedSteps / knownSteps) * 100)));
    return (
      <span className="grouped-progress" title={`Steps: ${completedSteps} of ${knownSteps} completed`}>
        <span className="grouped-progress-track" aria-hidden>
          <span className="grouped-progress-fill" style={{ width: `${pct}%` }} data-complete={completedSteps >= knownSteps || undefined} />
        </span>
        <span className="grouped-progress-label">{completedSteps}/{knownSteps}</span>
      </span>
    );
  }
  const childTotal = Math.max(0, task.subtree.total - 1);
  if (childTotal > 0) {
    const selfFinished = task.status === "finished" ? 1 : 0;
    const childDone = Math.max(0, task.subtree.finished - selfFinished);
    const pct = Math.max(0, Math.min(100, Math.round((childDone / childTotal) * 100)));
    return (
      <span className="grouped-progress" title={`Subtasks: ${childDone} of ${childTotal} finished`}>
        <span className="grouped-progress-track" aria-hidden>
          <span className="grouped-progress-fill" style={{ width: `${pct}%` }} data-complete={childDone >= childTotal || undefined} />
        </span>
        <span className="grouped-progress-label">{childDone}/{childTotal}</span>
      </span>
    );
  }
  if (task.status === "held" && task.blockedBy.length > 0) {
    return (
      <span className="grouped-progress grouped-progress-blocked" title={`Blocked by ${task.blockedBy.length} prerequisite task${task.blockedBy.length === 1 ? "" : "s"}`}>
        Blocked · {task.blockedBy.length}
      </span>
    );
  }
  return <span className="grouped-progress grouped-muted">—</span>;
}

function WorkerName({ worker }: { worker: ReturnType<typeof workerPresentation> }) {
  return <span className="grouped-worker" title={worker.title}>
    {worker.workerId && <WorkerMark id={worker.workerId} label={worker.label} osFamily={worker.osFamily} />}
    <span className="truncate">{worker.label}</span>
  </span>;
}

function GroupSwitch({ group }: { group: ListGroup }) {
  const select = useWorkspaceStore(s => s.setListGroup);
  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (!isPlainKey(event)) return;
    const index = LIST_GROUPS.indexOf(group);
    const next = event.key === "Home" ? 0 : event.key === "End" ? LIST_GROUPS.length - 1
      : event.key === "ArrowRight" || event.key === "ArrowDown" ? (index + 1) % LIST_GROUPS.length
      : event.key === "ArrowLeft" || event.key === "ArrowUp" ? (index + LIST_GROUPS.length - 1) % LIST_GROUPS.length : null;
    if (next === null) return;
    event.preventDefault();
    select(LIST_GROUPS[next]);
    event.currentTarget.querySelectorAll("button")[next].focus();
  }
  return <div className="projection-switch" role="radiogroup" aria-label="Group by" onKeyDown={onKeyDown}>
    <GlidingPill activeKey={group} />
    {LIST_GROUPS.map(id => <button key={id} type="button" role="radio" className="projection-switch-btn"
      data-active={id === group} aria-checked={id === group} tabIndex={id === group ? 0 : -1} onClick={() => select(id)}>
      <span className="control-content">{labels[id]}</span>
    </button>)}
  </div>;
}

function ActiveTime({ task }: { task: SnapshotTaskSummary }) {
  const observation = useDispatchSelector((s) => (s.connected ? s.observations.get(task.id) : undefined));
  const active = liveActiveMs(task, observation, useTaskClock());
  return active > 0 ? formatDuration(0, active) : formatActiveTime(task.rounds);
}

interface Props {
  tasks: readonly SnapshotTaskSummary[];
  workers: readonly WorkerRecord[];
  relationTasks?: readonly SnapshotTaskSummary[];
  selectedTaskId: string | null;
  onSelectTask: (id: string, order: string[]) => void;
}

export default function GroupedTaskList(props: Props) {
  const group = useWorkspaceStore(s => s.listGroup);
  const slots = useWorkspaceStore(s => s.slotsOpen);
  const setSlots = useWorkspaceStore(s => s.setSlotsOpen);
  const [query, setQuery] = useState("");
  const deferredQuery = useDeferredValue(query);
  const search = useRef<HTMLInputElement>(null);
  function clearFilter() {
    setQuery("");
    search.current?.focus();
  }
  return <section className="grouped-tasks" aria-label="Task groups" data-group={group}>
    <div className="grouped-toolbar">
      <span>Group by:</span>
      <GroupSwitch group={group} />
      {!slots && (
        <label className="grouped-search">
          <Search size={13} aria-hidden />
          <input
            ref={search}
            type="search"
            value={query}
            onChange={e => setQuery(e.target.value)}
            placeholder="Filter tasks…"
            aria-label="Filter list tasks"
          />
          {query && (
            <button type="button" className="grouped-search-clear" aria-label="Clear filter" onClick={clearFilter}>
              <X size={12} aria-hidden />
            </button>
          )}
        </label>
      )}
      {group === "worker" && <Button size="sm" aria-label="Slots and timeline" title="Slots and timeline"
        aria-pressed={slots} onClick={() => startTransition(() => setSlots(!slots))}>
        <GanttChart size={15} aria-hidden /><span>Slots and timeline</span>
      </Button>}
    </div>
    {slots ? (
      <Suspense fallback={<div className="surface-loading" role="status">Loading slots…</div>}>
        <Slots {...props} />
      </Suspense>
    ) : <TaskRows {...props} group={group} filterQuery={deferredQuery} onClearFilter={clearFilter} />}
  </section>;
}

function TaskRows({ tasks, selectedTaskId, onSelectTask, group, filterQuery, onClearFilter }: Props & {
  group: ListGroup;
  filterQuery: string;
  onClearFilter: () => void;
}) {
  const workerById = useCardFactsSelector((s) => s.workerById);
  const observeCard = useObserveCard();
  const filteredTasks = useMemo(() => {
    const term = filterQuery.trim().toLowerCase();
    if (!term) return tasks;
    return tasks.filter(task => {
      const worker = workerPresentation(task, workerById, null).label;
      return (
        task.title.toLowerCase().includes(term) ||
        task.id.toLowerCase().includes(term) ||
        (task.handle?.toLowerCase().includes(term) ?? false) ||
        (task.role?.toLowerCase().includes(term) ?? false) ||
        TASK_STATUS_META[task.status].label.toLowerCase().includes(term) ||
        worker.toLowerCase().includes(term)
      );
    });
  }, [tasks, filterQuery, workerById]);
  const { groups, order } = useMemo(() => groupedTasks(filteredTasks, group, workerById), [filteredTasks, group, workerById]);
  const selectRow = useCallback((id: string) => onSelectTask(id, order), [onSelectTask, order]);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const list = useRef<HTMLDivElement>(null);
  const focused = useRef<{ row: HTMLButtonElement; top: number; index: number } | null>(null);
  const readingId = useWorkspaceStore(s => s.surface?.kind === "task" ? s.surface.reading.id : null);

  function toggleGroup(groupKey: string) {
    setCollapsed(prev => {
      const next = new Set(prev);
      if (next.has(groupKey)) next.delete(groupKey);
      else next.add(groupKey);
      return next;
    });
  }

  useLayoutEffect(() => {
    if (selectedTaskId) list.current?.querySelector('[data-selected]')?.scrollIntoView?.({ block: "nearest" });
  }, [selectedTaskId]);

  useLayoutEffect(() => {
    const port = list.current;
    const previous = focused.current;
    if (!port || !previous) return;
    const { row, top, index } = previous;
    const nextIndex = order.indexOf(row.dataset.taskId!);
    const next = row.offsetTop;
    focused.current = { row, top: next, index: nextIndex };
    if (index === nextIndex || nextIndex < 0 || top === next || !row.matches(":focus-visible")) return;
    // Compare both positions with the current scroll, not the scroll at focus time.
    const first = port.scrollTop + port.querySelector<HTMLElement>(".grouped-columns")!.offsetHeight;
    const last = port.scrollTop + port.clientHeight - row.offsetHeight;
    if (top >= first && top <= last && (next < first || next > last)) {
      row.scrollIntoView({ block: "nearest" });
    }
  }, [order]);

  function move(event: KeyboardEvent<HTMLDivElement>) {
    if (!isPlainKey(event) || !(event.target instanceof HTMLButtonElement) || !event.target.dataset.taskId) return;
    const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>("button[data-task-id]"));
    const index = buttons.indexOf(event.target);
    if (index < 0) return;
    const next = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1
      : event.key === "ArrowDown" || event.key === "j" ? index + 1
      : event.key === "ArrowUp" || event.key === "k" ? index - 1 : null;
    if (next === null) return;
    event.preventDefault();
    buttons[next]?.focus();
  }

  if (!order.length) return <AtlasEmptyBoard activeStatusLabel={filterQuery.trim() ? `Filter: ${filterQuery.trim()}` : null}
    showAll={Boolean(filterQuery.trim())} onClearFilter={onClearFilter}
    standaloneHistoryCount={tasks.length} historyTitle="No unarchived Tasks in this list" />;

  const activeId = selectedTaskId ?? readingId;

  return <div className="grouped-body" ref={list} onKeyDown={move}
    onFocus={({ target }) => {
      if (target instanceof HTMLButtonElement && target.dataset.taskId) {
        focused.current = { row: target, top: target.offsetTop, index: order.indexOf(target.dataset.taskId) };
      }
    }}
    onBlur={() => { focused.current = null; }}>
    <div className="grouped-grid grouped-columns" aria-hidden>
      <span>{group !== "status" && "Status"}</span>
      <span>Task</span>
      <span className="grouped-progress-col">Progress</span>
      {group !== "role" && <span className="grouped-role">Role</span>}
      {group !== "worker" ? <span className="grouped-worker">Worker</span> : <span className="grouped-slot">Slot</span>}
      <span className="grouped-model">Model</span>
      <span className="grouped-output">Output</span>
      <span className="grouped-rounds">Rounds</span>
      <span className="grouped-tokens">Tokens</span>
      <span className="grouped-active">Active</span>
      <span>Updated</span>
    </div>
    {groups.flatMap(({ key, label, rows }) => {
      const groupKey = `${group}:${key ?? ""}`;
      const isCollapsed = collapsed.has(groupKey);
      return [
        <h2 key={`group:${groupKey}`} className="grouped-heading-wrap">
          <button type="button" className="grouped-heading"
            aria-expanded={!isCollapsed} onClick={() => toggleGroup(groupKey)}>
            <ChevronRight size={14} className="grouped-chevron" data-open={!isCollapsed || undefined} aria-hidden />
            {group === "worker" ? <WorkerName worker={workerPresentation({ ...rows[0], slotId: null }, workerById, null)} />
              : group === "status" ? <TaskCardStatus state={rows[0].status} />
              : <><Shield size={14} aria-hidden /><span className="truncate" title={label}>{label}</span></>}
            <span className="grouped-count">{formatCount(rows.length)}</span>
          </button>
        </h2>,
        ...(isCollapsed ? [] : rows.map(task => (
          <GroupedTaskRow
            key={task.id}
            task={task}
            group={group}
            workerById={workerById}
            selected={activeId === task.id}
            observeCard={observeCard}
            onSelect={selectRow}
          />
        ))),
      ];
    })}
  </div>;
}

const GroupedTaskRow = memo(function GroupedTaskRow({
  task,
  group,
  workerById,
  selected,
  observeCard,
  onSelect,
}: {
  task: SnapshotTaskSummary;
  group: ListGroup;
  workerById: ReadonlyMap<string, WorkerRecord>;
  selected: boolean;
  observeCard?: ReturnType<typeof useObserveCard>;
  onSelect: (id: string) => void;
}) {
  const facts = useTaskCardFact(task.id);
  const current = facts && facts.updatedAtMs >= task.updatedAtMs ? facts : null;
  const tags = current?.tags.filter(tag => !task.role || tag !== `role:${task.role}`);
  const failedRun = task.status === "finished" && current?.failed;
  const worker = workerPresentation(task, workerById, null);
  const title = task.title || task.id;
  const status = TASK_STATUS_META[task.status].label;
  const slot = holdsClaim(task) ? slotLabel(task.slotId) : null;
  const rawModel = facts?.runModel ?? task.executorKind ?? null;
  const modelLabel = rawModel ? compactModelLabel(rawModel) : null;
  const usage = task.rounds.usage ?? facts?.rounds.usage ?? null;
  const totalTokens = tokenCount(usage);
  const outputLabel = facts?.links.length
    ? `${facts.links[0].shortLabel}${facts.links.length > 1 ? ` +${facts.links.length - 1}` : ""}`
    : facts?.totalArtifacts
      ? `${facts.totalArtifacts} ${facts.totalArtifacts === 1 ? "file" : "files"}`
      : facts?.resultExcerpt
        ? "Result"
        : null;
  const outputTitle = facts?.links.length
    ? facts.links.map(link => link.fullLabel).join(", ")
    : facts?.firstArtifact ?? facts?.resultExcerpt ?? undefined;

  return <button className="grouped-task-row grouped-grid" type="button" ref={observeCard}
    data-status={task.status} data-salience={taskSalience(task.status)}
    data-task-id={task.id} data-selected={selected || undefined}
    aria-label={`${title} — ${status}${failedRun ? " · Failed run" : ""} · ${worker.label}${task.role ? ` · ${task.role}` : ""}`}
    aria-description={tags?.length ? `Tags: ${tags.join(", ")}` : undefined}
    onClick={() => onSelect(task.id)}>
    {group === "status" ? (
      <span className="task-card-status" data-status={task.status}>
        <TaskStatusIcon status={task.status} size={16} label={status} />
      </span>
    ) : <TaskCardStatus state={task.status} />}
    <span className="grouped-identity">
      {failedRun && <span className="shrink-0 text-(color:--status-failed-fg)">Failed run</span>}
      <span className="grouped-title truncate" title={title}>{title}</span>
      {tags?.length ? <span className="grouped-tag truncate" title={tags.join(", ")}>{tags[0]}{tags.length > 1 && ` +${tags.length - 1}`}</span> : null}
    </span>
    <ProgressCell task={task} />
    {group !== "role" && <span className="grouped-role truncate" title={task.role ?? "No role"}>{task.role ?? "—"}</span>}
    {group !== "worker" ? <WorkerName worker={worker} /> : <span className="grouped-slot truncate">{slot ?? "—"}</span>}
    <span className="grouped-model truncate" title={rawModel ?? undefined}>{modelLabel ?? "—"}</span>
    <span className="grouped-output truncate" data-kind={facts?.links.length ? "link" : undefined} title={outputTitle}>{outputLabel ?? "—"}</span>
    <span className="grouped-rounds">{formatCount(task.rounds.observed)}</span>
    <span className="grouped-tokens truncate" title={tokenTitle(usage)}>{totalTokens != null ? formatCompactTokens(totalTokens) : "—"}</span>
    <span className="grouped-active">{task.status === "running" ? <ActiveTime task={task} /> : formatActiveTime(task.rounds)}</span>
    <time className="truncate" title={formatTimestamp(task.updatedAtMs)}>{formatCompactDateTime(task.updatedAtMs)}</time>
  </button>;
});
