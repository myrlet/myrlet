import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { TimelinePlot } from "./TimelinePlot";
import { slotMix } from "../../model/dispatch";
import { concurrency } from "../../model/concurrency";
import { chatHeader } from "../../model/chatHeader";
import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { useTaskClock } from "../../state/TaskClockContext";
import { compareSlotOrder } from "../../model/taskRouting";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { WorkerLaneHeader } from "./WorkerLaneHeader";
import { workerState } from "./workerFilters";
import { TaskCardStatus } from "../StatusBadge";
import { isTaskTerminal } from "../../model/taskState";
import { workerLabel } from "../../model/workerPresence";
import { DropdownMenu, MenuItem } from "../../shared/ui/DropdownMenu";
import { formatCompactDateTime, formatDurationMs, slotLabel } from "../../format";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";

type Interval = { point?: boolean; settled?: boolean; start: number; end: number; state: "Running" | "Idle" | "Failed"; task: SnapshotTaskSummary; round: number };

const ticks = [0, 25, 50, 75, 100];

type Marker = { at: number; label: string; kind: "merged" | "rework" | "pr" | "round" };
type LaneEvent = Marker & { task: SnapshotTaskSummary };

function intervalLabel({ task, start, end, state, point, round }: Interval) {
  const stamp = formatCompactDateTime(start, "second");
  const info = `${task.title} · Round ${round}`;
  return point ? `${info} · Last observed ${state} · Started ${stamp} · End unknown`
    : `${info} · ${state} · ${stamp} → ${formatCompactDateTime(end, "second")} · ${formatDurationMs(end - start)}`;
}

// The lane is the hit target. The marks retain their time coordinates even
// when several boundaries occupy one pixel. Each observation stays reachable.
function LaneTrack({ label, intervals, events, since, now, width, onOpen }: {
  label: string; intervals: Interval[]; events: LaneEvent[]; since: number; now: number;
  width: number; onOpen: TimelineProps["onOpen"];
}) {
  const percent = (at: number) => Math.max(0, Math.min(100, 100 * (at - since) / (now - since)));
  const entries = [
    ...intervals.map(row => ({ task: row.task, at: row.start, label: intervalLabel(row) })),
    ...events.filter(event => event.kind !== "round").map(({ task, at, label }) => ({
      task, at, label: `${task.title} · ${label} · ${formatCompactDateTime(at, "second")}`,
    })),
  ].sort((a, b) => a.at - b.at);
  const first = entries[0];
  const trigger = <button type="button" className="timeline-track"
    aria-label={entries.length === 1 ? `Open ${first.label}` : `${label} · ${entries.length} events`}
    title={entries.length === 1 ? first.label : "Choose an event"}
    onClick={entries.length === 1 ? () => onOpen?.(first.task.id) : undefined}>
    <span className="timeline-strip" aria-hidden="true">
      {intervals.map(row => {
        const { task, start, end, round, state } = row;
        const left = percent(state === "Failed" ? end : start);
        const span = percent(end) - left;
        const handle = task.handle ? `@${task.handle}` : `#${task.id.slice(-6)}`;
        const key = `${task.id}/${round}/${state}`;
        return row.point
          ? <span key={key} className="timeline-point" data-before={left > 50 || undefined} style={{left: `${left}%`}}>
              <span className="truncate">{formatCompactDateTime(start, "second")}<span className="point-handle"> · {handle}</span></span>
            </span>
          : <span key={key} data-state={state} style={{left: `${left}%`, width: `${span}%`}}>
              {state === "Running" && span * width / 100 >= Math.max(56, handle.length * 7 + 12) && <span>{handle}</span>}
            </span>;
      })}
      {events.map(({ at, kind, task }, i) => <span key={`${task.id}/${at}/${i}`} className="timeline-event"
        data-kind={kind} style={{left: `${percent(at)}%`}} />)}
    </span>
  </button>;
  if (entries.length === 1) return trigger;
  return <DropdownMenu label={`${label} events`} trigger={trigger} className="timeline-events">
    {entries.map(({ task, at, label }, i) => <MenuItem key={`${task.id}/${at}/${i}`}
      onClick={() => onOpen?.(task.id)}>{label}</MenuItem>)}
  </DropdownMenu>;
}

// The latest visible task is a full-size target even when its round is shorter
// than one pixel. Earlier tasks on the same slot are reachable via J/K.
function SlotHistory({ label, intervals, onOpen }: {
  label: string; intervals: Interval[]; onOpen: TimelineProps["onOpen"];
}) {
  const recent = [...intervals].sort((a, b) => b.end - a.end || b.start - a.start);
  const order = [...new Set(recent.map(row => row.task.id))];
  const { task } = recent[0];
  const rounds = recent.filter(row => row.state === "Running");
  const only = rounds.length === 1 && rounds[0].settled ? rounds[0] : null;
  const detail = order.length > 1 ? `${order.length} tasks`
    : only ? formatDurationMs(only.end - only.start) : null;
  return <button type="button" className="slot-open slot-history" onClick={() => onOpen?.(task.id, order)}>
    <span className="slot-number">{label}</span>
    <span className="slot-title">{order.length > 1 && "Latest · "}{task.title || task.id}</span>
    <span className="slot-past">History{detail && ` · ${detail}`}</span>
  </button>;
}

interface TimelineProps {
  tasks: readonly SnapshotTaskSummary[];
  groups: readonly { worker: WorkerRecord; claims: SnapshotTaskSummary[] }[];
  selectedTaskId?: string | null;
  onOpen?: (id: string, history?: string[]) => void;
  onHover?: (id: string | null) => void;
  relation?: (id: string) => string | undefined;
}

export function SlotTimeline({ tasks, groups, selectedTaskId, onOpen, onHover, relation }: TimelineProps) {
  const axis = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const { connected, observations, timelineWindow, setTimelineWindow, byId, messages = [] } = useDispatchFacts();
  const { factsById, workerById, workers = [], inboxSummaryByTask, onOpenInboxForTask, observeCard } = useTaskCardFacts();
  const inspectWorker = useWorkspaceStore(s => s.openWorkersWorkbench);
  const clock = useTaskClock();
  const auto = timelineWindow === "auto";
  const hours = auto ? 12 : timelineWindow;
  const timeline = useMemo(() => {
    const cutoff = clock - hours * 3600000;
    // Claims own the rows. Observed rounds only populate the time column.
    const lanes = new Map<string, { key: string; id: string; slotId: string | null; claim?: SnapshotTaskSummary; intervals: Interval[] }>();
    for (const { worker, claims } of groups) for (const claim of claims) {
      const key = `${worker.workerId}/${claim.slotId ?? `unknown:${claim.id}`}`;
      lanes.set(key, { key, id: worker.workerId, slotId: claim.slotId, claim, intervals: [] });
    }
    if (hours) for (const t of tasks) {
      if (!t.claimedWorkerId || !t.slotId) continue;
      const task = byId.get(t.id) ?? t;
      const rows = observations.get(t.id)?.rounds;
      if (!rows) continue;
      const key = `${t.claimedWorkerId}/${t.slotId}`;
      const intervals = lanes.get(key)?.intervals ?? [];
      const online = connected && t.workerOnline && workerById.get(t.claimedWorkerId)?.online === true;
      for (const [i, r] of rows.entries()) {
        // A lost connection supplies no end stamp. Keep the known start as a point.
        const current = t.rounds.current === r.number && (t.status === "running" || t.status === "closing");
        const end = r.endedAtMs ?? (current ? online ? clock : r.startedAtMs : null);
        if (end == null || end < r.startedAtMs || r.startedAtMs > clock) continue;
        const facts = factsById.get(t.id);
        const failed = r.number === t.rounds.observed && facts?.failed && facts.updatedAtMs >= t.updatedAtMs;
        intervals.push({ start: r.startedAtMs, end, state: "Running", settled: r.endedAtMs != null,
          point: r.endedAtMs == null && !online, task, round: r.number });
        if (failed && r.endedAtMs != null) intervals.push({ start: r.startedAtMs, end, state: "Failed", task, round: r.number });
        const following = rows[i + 1];
        const idle = t.status === "idle" && t.rounds.observed === r.number;
        const next = following?.number === r.number + 1 ? following.startedAtMs : idle ? online ? clock : end : null;
        if ((r.reason === "idle" || r.reason === "interrupted") && next != null && next >= end && end <= clock) {
          intervals.push({ start: end, end: next, state: "Idle", point: idle && !online, task, round: r.number });
        }
      }
      if (intervals.length && !lanes.has(key)) {
        const id = t.claimedWorkerId;
        lanes.set(key, { key, id, slotId: t.slotId, intervals });
      }
    }
    const loaded = [...lanes.values()].flatMap(lane => lane.intervals);
    const live = loaded.filter(row => row.state === "Running" && !row.settled && !row.point);
    const latest = loaded.length
      ? loaded.reduce((time, row) => Math.max(time, Math.min(clock, row.end)), Number.NEGATIVE_INFINITY)
      : clock;
    const historical = auto && loaded.length > 0 && latest < clock && live.length === 0;
    const now = historical ? latest : clock;
    const focus = live.length ? live : loaded.filter(row => row.state === "Running" &&
      (row.end === latest || (historical && !row.settled)));
    const first = focus.reduce((start, row) => Math.min(start, row.start), now);
    const windowStart = auto && historical ? now - hours * 3600000 : cutoff;
    const since = auto ? Math.max(windowStart, now - Math.max(300000, (now - first) * 1.25)) : cutoff;
    const duration = now - since;
    const seconds = duration <= 600000;
    const ordered = [...lanes.values()]
      .map(lane => ({ ...lane, intervals: lane.intervals.filter(row => row.end >= since && row.start <= now) }))
      .filter(lane => lane.claim || lane.intervals.length)
      .sort(compareSlotOrder);
    const intervals = ordered.flatMap(lane => lane.intervals);
    const hasPoints = intervals.some(row => row.point);
    const incomplete = loaded.some(row => row.point && row.state === "Running");
    const showTime = !!hours;
    const fixed = showTime && !auto;
    const occupied = ordered.filter(lane => lane.claim);
    const allOutside = fixed && occupied.length > 0 && occupied.every(lane => {
      const claim = lane.claim!;
      const last = observations.get(claim.id)?.rounds?.at(-1);
      return !lane.intervals.length && !!last && last.number === claim.rounds.observed &&
        (last.endedAtMs ?? last.startedAtMs) < since;
    });
    return { historical, now, since, duration, seconds, ordered, intervals, hasPoints, incomplete, showTime, occupied, allOutside };
  }, [clock, hours, auto, groups, tasks, byId, observations, connected, workerById, factsById]);

  const { historical, now, since, duration, seconds, ordered, intervals, hasPoints, incomplete, showTime, occupied, allOutside } = timeline;

  useLayoutEffect(() => {
    if (!axis.current || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    observer.observe(axis.current);
    return () => observer.disconnect();
  }, [showTime]);

  const reports = useMemo(() => {
    const map = new Map<string, Marker[]>();
    if (!hours) return map;
    for (const message of messages) {
      if (!message.taskId || message.createdAtMs < since || message.createdAtMs > now) continue;
      const { label, pr, status } = chatHeader(message.markdown);
      if (!label || (status !== "merged" && status !== "changes-requested" && !pr)) continue;
      const list = map.get(message.taskId) ?? [];
      list.push({ at: message.createdAtMs, kind: status === "merged" ? "merged" : status === "changes-requested" ? "rework" : "pr", label: `${label}${pr ? ` · PR #${pr}` : ""}` });
      map.set(message.taskId, list);
    }
    return map;
  }, [hours, messages, since, now]);
  const mix = slotMix(workers, tasks);
  const waitingCount = tasks.filter(t => !t.archivedAtMs && (t.status === "queued" || t.status === "held")).length;
  const [previewTaskId, setPreviewTaskId] = useState<string | null>(null);
  const previewTask = hours && previewTaskId ? byId.get(previewTaskId) ?? null : null;
  return <section className="slot-timeline" aria-label="Slot timeline" data-timed={!!hours || undefined}>
    <div className="timeline-tools">
      <button aria-pressed={!hours} onClick={() => setTimelineWindow(0)}>Slots</button>
      <button aria-pressed={!!hours} aria-expanded={!!hours} onClick={() => { if (!hours) setTimelineWindow("auto"); }}>Timeline</button>
      {!!hours && <><button aria-pressed={auto} title="Fit current rounds or the latest recorded activity within 12 hours" onClick={() => setTimelineWindow("auto")}>Auto-fit</button>
        {([2, 12] as const).map(h => <button key={h} aria-pressed={timelineWindow === h} onClick={() => setTimelineWindow(h)}>{h}h</button>)}
        {historical
          ? <span className="timeline-stale">Last observed {formatCompactDateTime(now)}</span>
          : <span className="timeline-anchor">{auto
            ? `Now ${formatCompactDateTime(now)}`
            : `Through now · ${formatCompactDateTime(since)} → ${formatCompactDateTime(now)}`}</span>}
        {hasPoints && <span className="timeline-stale">○ Start only · end unknown</span>}
        <span className="timeline-key">{["Running", "Idle", "Failed"].map(state =>
          intervals.some(row => !row.point && row.state === state) && <i key={state} data-key={state}>{state}</i>)}</span></>}
      {(waitingCount > 0 || mix.slots > 0) && (
        <span className="timeline-queue-strip tabular" aria-label="Queue and slot summary">
          {waitingCount > 0 && <span>Waiting <strong>{waitingCount}</strong></span>}
          {mix.slots > 0 && <span>Slots <strong>{mix.occupied}/{mix.slots}</strong></span>}
        </span>
      )}
    </div>
    <div className="timeline-body-wrap" data-has-preview={!!previewTask || undefined}>
    <TimelinePlot incomplete={incomplete || !showTime} plot={concurrency(intervals, since, now)} capacity={mix.slots} since={since} now={now}>
      <div className="timeline-axis">
        {!hours ? <span className="timeline-slots-head">
          <span>Slot · Task</span><span className="dock-updated">Last update</span>
        </span> : <>
          <span>Slot · Task</span>
          <div ref={axis}>{ticks.map(tick => <time key={tick} style={{ left: `${tick}%` }}>
            {tick === 100 && !historical ? "now" : formatCompactDateTime(since + duration * tick / 100, seconds ? "second" : "minute").slice(seconds ? -8 : -5)}
          </time>)}</div>
        </>}
      </div>
      {allOutside && <div className="timeline-window-note" role="status">
        {occupied.length} occupied {occupied.length === 1 ? "slot" : "slots"} retained · before this {hours}h window
      </div>}
      {groups.map(({ worker, claims }) => {
        const rows = ordered.filter(row => row.id === worker.workerId);
        const hidden = Math.max(0, worker.activeTasks - claims.length);
        return <section className="worker-section" key={worker.workerId}
          data-state={workerState(worker)} data-empty={!rows.length && !hidden || undefined} tabIndex={-1} aria-label={workerLabel(worker)}>
          <WorkerLaneHeader worker={worker} claims={claims} onSelect={() => inspectWorker(worker.workerId)} />
          {rows.map(({ key, intervals, slotId, claim }) => {
            const pending = claim && inboxSummaryByTask?.get(claim.id)?.pendingDecisionCount;
            const label = slotLabel(slotId) ?? "Slot ?";
            const lastRound = claim && observations.get(claim.id)?.rounds?.at(-1);
            const outside = lastRound && lastRound.number === claim?.rounds.observed &&
              (lastRound.endedAtMs ?? lastRound.startedAtMs) < since;
            // Preserve normal slot traversal unless the lane also contains older tasks.
            const order = claim && intervals.some(row => row.task.id !== claim.id)
              ? [...new Set([claim.id, ...intervals.slice().sort((a, b) => b.end - a.end).map(row => row.task.id)])]
              : undefined;
            const events: LaneEvent[] = [];
            for (const row of intervals) {
              if (row.state !== "Running") continue;
              for (const mark of reports.get(row.task.id) ?? []) {
                if (mark.at >= row.start && mark.at < row.end) events.push({ ...mark, task: row.task });
              }
              if (row.settled && row.end <= now) events.push({ at: row.end, kind: "round", task: row.task, label: `Round ${row.round} ended` });
            }
            return <div className="timeline-lane" key={key} data-task-id={claim?.id} data-status={claim?.status}
              ref={claim ? observeCard : undefined} data-relation={claim && relation?.(claim.id)}
              onMouseEnter={() => { onHover?.(claim?.id ?? null); if (hours && claim) setPreviewTaskId(claim.id); }}
              onMouseLeave={() => onHover?.(null)}>
              <span className="timeline-label">
                {claim ? <button type="button" className="slot-open" aria-pressed={claim.id === selectedTaskId}
                  onFocus={() => onHover?.(claim.id)} onBlur={() => onHover?.(null)} onClick={() => onOpen?.(claim.id, order)}>
                  <span className="slot-number">{label}</span>
                  {!hours && <span className="dock-identity truncate" aria-hidden="true">{claim.handle ? `@${claim.handle}` : `#${claim.id.slice(-6)}`}</span>}
                  <span className="slot-title" title={claim.title}>{claim.title || claim.id}</span>
                  {isTaskTerminal(claim) ? <span>Claim held</span> : <TaskCardStatus state={claim.status} stale={worker.online && (!connected || !claim.workerOnline)} />}
                  {!hours && <time className="dock-updated" dateTime={new Date(claim.updatedAtMs).toISOString()}>{formatCompactDateTime(claim.updatedAtMs)}</time>}
                </button> : <SlotHistory label={label} intervals={intervals} onOpen={onOpen} />}
                {!!pending && onOpenInboxForTask && claim && <button type="button" className="slot-decision"
                  onClick={() => onOpenInboxForTask(claim.id)}>{pending === 1 ? "Decision" : `${pending} decisions`}</button>}
              </span>
              {!!hours && (intervals.length
                ? <LaneTrack label={label} intervals={intervals} events={events} since={since} now={now} width={width} onOpen={onOpen} />
                : <span className="slot-no-time">
                  {!lastRound ? "Timing unavailable" : outside
                    ? `Round ${lastRound.number} ${lastRound.endedAtMs == null ? "started" : "ended"} at ${formatCompactDateTime(lastRound.endedAtMs ?? lastRound.startedAtMs, "second")}${allOutside ? "" : " · Before window"}`
                    : "No interval in view"}
                </span>)}
            </div>;
          })}
          {hidden > 0 && <div className="worker-outside-notice" role="status">
            <span>{hidden} other occupied {hidden === 1 ? "slot" : "slots"} outside this view</span>
            <button type="button" className="worker-outside-action" onClick={() => inspectWorker(worker.workerId)}>Inspect worker</button>
          </div>}
        </section>;
      })}
    </TimelinePlot>
    {previewTask && (
      <aside className="timeline-side-preview" aria-label="Task quick preview">
        <div className="timeline-preview-head">
          <strong className="truncate">{previewTask.title}</strong>
          <button type="button" className="timeline-preview-close" aria-label="Close preview" onClick={() => setPreviewTaskId(null)}>×</button>
        </div>
        <div className="timeline-preview-meta tabular">
          <span>{previewTask.handle ? `@${previewTask.handle}` : `#${previewTask.id.slice(-6)}`}</span>
          {previewTask.slotId && <span>{slotLabel(previewTask.slotId)}</span>}
          {previewTask.rounds.knownSteps > 0 && <span>{previewTask.rounds.completedSteps}/{previewTask.rounds.knownSteps} steps</span>}
        </div>
        <div className="timeline-preview-updated tabular">Updated {formatCompactDateTime(previewTask.updatedAtMs)}</div>
        <button type="button" className="timeline-preview-open" onClick={() => onOpen?.(previewTask.id)}>Open Workbench ↗</button>
      </aside>
    )}
    </div>
  </section>;
}
