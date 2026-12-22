import "./timeline.css";
import { useLayoutEffect, useRef, useState } from "react";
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
import { Tooltip } from "../../shared/ui/Tooltip";
import { formatCompactDateTime, formatDurationMs, slotLabel } from "../../format";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";

type Interval = { point?: boolean; settled?: boolean; start: number; end: number; state: "Running" | "Idle" | "Failed"; task: SnapshotTaskSummary; round: number };

const ticks = [0, 25, 50, 75, 100];

/** Only the bar geometry is clipped. The tooltip describes the original interval. */
function SlotSegment({ interval, since, now, onOpen, labelWidth }: {
  interval: Interval; since: number; now: number; labelWidth: number; onOpen?: (id: string) => void;
}) {
  const { task, start, end, round, state } = interval;
  const percent = (time: number) => Math.min(100, Math.max(0, 100 * (time - since) / (now - since)));
  const left = percent(state === "Failed" ? end : start);
  const handle = task.handle ? `@${task.handle}` : task.title.match(/^#\d+\b/)?.[0] ?? `#${task.id.slice(-6)}`;
  if (interval.point) {
    const stamp = formatCompactDateTime(start, "second");
    const label = `${handle} · Round ${round} · Last observed ${state} · Started ${stamp} · End unknown`;
    return <Tooltip label={`${task.title} · ${label}`}>
      <button type="button" className="timeline-point" data-before={left > 50 || undefined}
        onClick={() => onOpen?.(task.id)} aria-label={`Open ${task.title} · ${label}`}
        style={{ left: `${left}%` }}>
        <span className="truncate">{stamp}<span className="point-handle"> · {handle}</span></span>
      </button>
    </Tooltip>;
  }
  const range = `${formatCompactDateTime(start, "second")} → ${formatCompactDateTime(end, "second")}`;
  const info = `${handle} · Round ${round} · ${state}`;
  const duration = formatDurationMs(end - start);
  return <Tooltip label={<span className="slot-tip">
    <strong>{task.title}</strong><span>{info}</span><span>{range} · {duration}</span>
    <span>Open Task ↗</span>
  </span>}>
    <button type="button" data-state={state} onClick={() => onOpen?.(task.id)}
      aria-label={`Open ${task.title} · ${info} · ${range} · ${duration}`}
      style={{ left: `${left}%`, width: `${percent(end) - left}%` }}>
      {state === "Running" && labelWidth >= Math.max(56, handle.length * 7 + 12) && <span>{handle}</span>}
    </button>
  </Tooltip>;
}

type Marker = { at: number; label: string; kind: "merged" | "rework" | "pr" | "round" };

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
  // With no trustworthy live endpoint, keep the last observation instead of
  // letting wall time stretch or empty the chart. The axis shows that timestamp.
  const historical = auto && loaded.length > 0 && latest < clock && live.length === 0;
  const now = historical ? latest : clock;
  const focus = live.length ? live : loaded.filter(row => row.state === "Running" &&
    (row.end === latest || (historical && !row.settled)));
  const first = focus.reduce((start, row) => Math.min(start, row.start), now);
  const windowStart = auto && historical ? now - hours * 3600000 : cutoff;
  const since = auto ? Math.max(windowStart, now - Math.max(300000, (now - first) * 1.25)) : cutoff;
  const duration = now - since;
  const seconds = duration <= 600000;
  // Snapshot order changes with activity. Keep each machine's Slots together.
  const ordered = [...lanes.values()]
    .map(lane => ({ ...lane, intervals: lane.intervals.filter(row => row.end >= since && row.start <= now) }))
    .filter(lane => lane.claim || lane.intervals.length)
    .sort(compareSlotOrder);
  const intervals = ordered.flatMap(lane => lane.intervals);
  const hasPoints = intervals.some(row => row.point);
  const incomplete = loaded.some(row => row.point && row.state === "Running");
  const showTime = !!hours;
  useLayoutEffect(() => {
    if (!axis.current || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    observer.observe(axis.current);
    return () => observer.disconnect();
  }, [showTime]);
  const reports = new Map<string, Marker[]>();
  if (hours) for (const message of messages) {
    if (!message.taskId || message.createdAtMs < since || message.createdAtMs > now) continue;
    const { label, pr, status } = chatHeader(message.markdown);
    if (!label || (status !== "merged" && status !== "changes-requested" && !pr)) continue;
    const list = reports.get(message.taskId) ?? [];
    list.push({ at: message.createdAtMs, kind: status === "merged" ? "merged" : status === "changes-requested" ? "rework" : "pr", label: `${label}${pr ? ` · PR #${pr}` : ""}` });
    reports.set(message.taskId, list);
  }
  return <section className="slot-timeline" aria-label="Slot timeline" data-timed={!!hours || undefined}>
    <div className="timeline-tools">
      <button aria-pressed={!hours} onClick={() => setTimelineWindow(0)}>Slots</button>
      <button aria-pressed={!!hours} aria-expanded={!!hours} onClick={() => { if (!hours) setTimelineWindow("auto"); }}>Timeline</button>
      {!!hours && <><button aria-pressed={auto} title="Fit current rounds or the latest recorded activity within 12 hours" onClick={() => setTimelineWindow("auto")}>Auto-fit</button>
        {([2, 12] as const).map(h => <button key={h} aria-pressed={timelineWindow === h} onClick={() => setTimelineWindow(h)}>{h}h</button>)}
        {historical && <span className="timeline-stale">Last observed {formatCompactDateTime(now)}</span>}
        {hasPoints && <span className="timeline-stale">○ Start only · end unknown</span>}
        <span className="timeline-key">{["Running", "Idle", "Failed"].map(state =>
          intervals.some(row => !row.point && row.state === state) && <i key={state} data-key={state}>{state}</i>)}</span></>}
    </div>
    <TimelinePlot incomplete={incomplete || !showTime} plot={concurrency(intervals, since, now)} capacity={slotMix(workers, tasks).slots} since={since} now={now}>
      <div className="timeline-axis">
        <span>Slot · Task</span>{!hours && <span className="dock-updated">Last update</span>}
        {!!hours && <div ref={axis}>{ticks.map(tick => <time key={tick} style={{ left: `${tick}%` }}>
          {tick === 100 && !historical ? "now" : formatCompactDateTime(since + duration * tick / 100, seconds ? "second" : "minute").slice(seconds ? -8 : -5)}
        </time>)}</div>}
      </div>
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
            const markers: { kind: Marker["kind"]; x: number; taskId?: string; labels: string[] }[] = [];
            const running = intervals.filter(row => row.state === "Running").sort((a,b) => a.start - b.start);
            for (const row of running) {
              const marks = (reports.get(row.task.id) ?? []).filter(r => r.at >= row.start && r.at < row.end);
              if (row.settled) marks.push({ at: row.end, kind: "round", label: `Round ${row.round} ended` });
              for (const { at, label, kind } of marks) {
                if (at < since || at > now) continue;
                const x = (at - since) / duration;
                const text = `${label} · ${formatCompactDateTime(at, "second")} · ${row.task.title}`;
                const prior = markers.at(-1);
                if (prior && (x - prior.x) * width < 9) {
                  prior.labels.push(text);
                  if (kind === "merged" || (prior.kind !== "merged" && (kind === "rework" || prior.kind === "round"))) prior.kind = kind;
                  if (prior.taskId !== row.task.id) prior.taskId = undefined;
                } else markers.push({ x, kind, taskId: row.task.id, labels: [text] });
              }
            }
            return <div className="timeline-lane" key={key} data-task-id={claim?.id} data-status={claim?.status}
              ref={claim ? observeCard : undefined} data-relation={claim && relation?.(claim.id)}
              onMouseEnter={() => onHover?.(claim?.id ?? null)} onMouseLeave={() => onHover?.(null)}>
              <span className="timeline-label">
                {claim ? <button type="button" className="slot-open" aria-pressed={claim.id === selectedTaskId}
                  onFocus={() => onHover?.(claim.id)} onBlur={() => onHover?.(null)} onClick={() => onOpen?.(claim.id)}>
                  <span className="slot-number">{label}</span>
                  {!hours && <span className="dock-identity truncate" aria-hidden="true">{claim.handle ? `@${claim.handle}` : `#${claim.id.slice(-6)}`}</span>}
                  <span className="slot-title" title={claim.title}>{claim.title || claim.id}</span>
                  {isTaskTerminal(claim) ? <span>Claim held</span> : <TaskCardStatus state={claim} stale={worker.online && (!connected || !claim.workerOnline)} />}
                  {!hours && <time className="dock-updated" dateTime={new Date(claim.updatedAtMs).toISOString()}>{formatCompactDateTime(claim.updatedAtMs)}</time>}
                </button> : <SlotHistory label={label} intervals={intervals} onOpen={onOpen} />}
                {!!pending && onOpenInboxForTask && claim && <button type="button" className="slot-decision"
                  onClick={() => onOpenInboxForTask(claim.id)}>{pending === 1 ? "Decision" : `${pending} decisions`}</button>}
              </span>
              {!!hours && <div>{intervals.map(interval => {
                const start = Math.max(0, (interval.start - since) / duration);
                const next = markers.find(mark => mark.x > start);
                const end = Math.min(next?.x ?? 1, (interval.end - since) / duration);
                return <SlotSegment key={`${interval.task.id}-${interval.round}-${interval.state}`} interval={interval}
                  since={since} now={now} onOpen={onOpen} labelWidth={(end - start) * width} />;
              })}
                {markers.map(({ x, labels, taskId, kind }) => <button key={`${taskId}/${labels[0]}`}
                  className="timeline-event" data-kind={kind} style={{ left: `${100 * x}%` }}
                  title={labels.join("\n")} aria-label={labels.join(" · ")} aria-disabled={!taskId} onClick={() => taskId && onOpen?.(taskId)} />)}
                {!intervals.length && <span className="slot-no-time">
                  {!lastRound ? "Timing unavailable" : outside
                    ? `Round ${lastRound.number} ${lastRound.endedAtMs == null ? "started" : "ended"} at ${formatCompactDateTime(lastRound.endedAtMs ?? lastRound.startedAtMs, "second")} · Before window`
                    : "No interval in view"}
                </span>}
              </div>}
            </div>;
          })}
          {hidden > 0 && <div className="worker-outside-notice" role="status">
            <span>{hidden} other occupied {hidden === 1 ? "slot" : "slots"} outside this view</span>
            <button type="button" className="worker-outside-action" onClick={() => inspectWorker(worker.workerId)}>Inspect worker</button>
          </div>}
        </section>;
      })}
    </TimelinePlot>
  </section>;
}
