import "./grouped-tasks.css";
import { lazy, Suspense, useLayoutEffect, useMemo, useRef, type KeyboardEvent } from "react";
import { GanttChart, Shield } from "lucide-react";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatCompactDateTime, formatCount, formatDuration, formatTimestamp, slotLabel, TASK_STATUS_META } from "../../format";
import { liveActiveMs } from "../../model/dispatch";
import { formatActiveTime } from "../../model/taskRounds";
import { groupedTasks } from "../../model/groupedTasks";
import { workerPresentation } from "../../model/taskRouting";
import { taskSalience } from "../../model/taskSalience";
import { holdsClaim } from "../../model/taskState";
import { LIST_GROUPS, type ListGroup } from "../../model/workspaceMode";
import { Button } from "../../shared/ui/Button";
import { GlidingPill } from "../../shared/ui/GlidingPill";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskClock } from "../../state/TaskClockContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { AtlasEmptyBoard } from "../atlas/AtlasChrome";
import { TaskCardStatus, TaskStatusIcon } from "../StatusBadge";
import { WorkerMark } from "../workers/WorkerMark";

const Slots = lazy(() => import("../workers/ByWorkerCanvas").then(module => ({ default: module.ByWorkerCanvas })));
const labels = { worker: "Worker", role: "Role", status: "Status" };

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
  const { observations, connected } = useDispatchFacts();
  const active = liveActiveMs(task, connected ? observations.get(task.id) : undefined, useTaskClock());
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
  return <section className="grouped-tasks" aria-label="Task groups" data-group={group}>
    <div className="grouped-toolbar">
      <span>Group by:</span>
      <GroupSwitch group={group} />
      {group === "worker" && <Button size="sm" aria-label="Slots and timeline" title="Slots and timeline"
        aria-pressed={slots} onClick={() => setSlots(!slots)}>
        <GanttChart size={15} aria-hidden /><span>Slots and timeline</span>
      </Button>}
    </div>
    {slots ? (
      <Suspense fallback={<div className="surface-loading" role="status">Loading slots…</div>}>
        <Slots {...props} />
      </Suspense>
    ) : <TaskRows key={group} {...props} group={group} />}
  </section>;
}

function TaskRows({ tasks, selectedTaskId, onSelectTask, group }: Props & { group: ListGroup }) {
  const { workerById, factsById, observeCard } = useTaskCardFacts();
  const { groups, order } = useMemo(() => groupedTasks(tasks, group, workerById), [tasks, group, workerById]);
  const list = useRef<HTMLDivElement>(null);
  const focused = useRef<{ row: HTMLButtonElement; top: number; index: number } | null>(null);
  const readingId = useWorkspaceStore(s => s.surface?.kind === "task" ? s.surface.reading.id : null);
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
    if (!isPlainKey(event) || !(event.target instanceof HTMLButtonElement)) return;
    const index = order.indexOf(event.target.dataset.taskId ?? "");
    const next = event.key === "Home" ? 0 : event.key === "End" ? order.length - 1
      : event.key === "ArrowDown" || event.key === "j" ? index + 1
      : event.key === "ArrowUp" || event.key === "k" ? index - 1 : null;
    if (next === null) return;
    event.preventDefault();
    event.currentTarget.querySelectorAll("button")[next]?.focus();
  }

  if (!order.length) return <AtlasEmptyBoard activeStatusLabel={null} showAll={false} onClearFilter={() => {}}
    standaloneHistoryCount={tasks.length} historyTitle="No unarchived Tasks in this list" />;

  function row(task: SnapshotTaskSummary) {
    const facts = factsById.get(task.id);
    const tags = facts && facts.updatedAtMs >= task.updatedAtMs
      ? facts.tags.filter(tag => !task.role || tag !== `role:${task.role}`) : null;
    const worker = workerPresentation(task, workerById, null);
    const title = task.title || task.id;
    const status = TASK_STATUS_META[task.status].label;
    const slot = holdsClaim(task) ? slotLabel(task.slotId) : null;
    return <button key={task.id} className="grouped-task-row grouped-grid" type="button" ref={observeCard}
      data-status={task.status} data-salience={taskSalience(task.status)}
      data-task-id={task.id} data-selected={(selectedTaskId ?? readingId) === task.id || undefined}
      aria-label={`${title} — ${status} · ${worker.label}${task.role ? ` · ${task.role}` : ""}`}
      aria-description={tags?.length ? `Tags: ${tags.join(", ")}` : undefined}
      onClick={() => onSelectTask(task.id, order)}>
      {group === "status" ? (
        <span className="task-card-status" data-status={task.status}>
          <TaskStatusIcon status={task.status} size={16} label={status} />
        </span>
      ) : <TaskCardStatus state={task.status} />}
      <span className="grouped-identity">
        <span className="grouped-title truncate" title={title}>{title}</span>
        {tags?.length ? <span className="grouped-tag truncate" title={tags.join(", ")}>{tags[0]}{tags.length > 1 && ` +${tags.length - 1}`}</span> : null}
      </span>
      {group !== "role" && <span className="grouped-role truncate" title={task.role ?? "No role"}>{task.role ?? "—"}</span>}
      {group !== "worker" ? <WorkerName worker={worker} /> : <span className="grouped-slot truncate">{slot ?? "—"}</span>}
      <span className="grouped-rounds">{formatCount(task.rounds.observed)}</span>
      <span className="grouped-active">{task.status === "running" ? <ActiveTime task={task} /> : formatActiveTime(task.rounds)}</span>
      <time className="truncate" title={formatTimestamp(task.updatedAtMs)}>{formatCompactDateTime(task.updatedAtMs)}</time>
    </button>;
  }

  return <div className="grouped-body" ref={list} onKeyDown={move}
    onFocus={({ target }) => {
      if (target instanceof HTMLButtonElement && target.dataset.taskId) {
        focused.current = { row: target, top: target.offsetTop, index: order.indexOf(target.dataset.taskId) };
      }
    }}
    onBlur={() => { focused.current = null; }}>
    <div className="grouped-grid grouped-columns" aria-hidden>
      <span>{group !== "status" && "Status"}</span><span>Task</span>
      {group !== "role" && <span className="grouped-role">Role</span>}
      {group !== "worker" ? <span className="grouped-worker">Worker</span> : <span className="grouped-slot">Slot</span>}
      <span className="grouped-rounds">Rounds</span><span className="grouped-active">Active</span><span>Updated</span>
    </div>
    {groups.flatMap(({ key, label, rows }) => [
      <h2 key={`group:${key ?? ""}`} className="grouped-heading">
        {group === "worker" ? <WorkerName worker={workerPresentation({ ...rows[0], slotId: null }, workerById, null)} />
          : group === "status" ? <TaskCardStatus state={rows[0].status} />
          : <><Shield size={14} aria-hidden /><span className="truncate" title={label}>{label}</span></>}
        <span className="grouped-count">{formatCount(rows.length)}</span>
      </h2>,
      ...rows.map(row),
    ])}
  </div>;
}
