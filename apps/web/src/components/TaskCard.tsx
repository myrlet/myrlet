import { CardReadout } from "./CardReadout";
import { WorkerMark } from "./workers/WorkerMark";
import { hiddenPendingBlockerAria, hiddenPendingBlockerCount } from "./atlas/blockerSample";
import type { InboxTaskSummary } from "../api/types";
import { ModelGlyph, modelFamily } from "./workers/ModelGlyph";
import { Tooltip } from "../shared/ui/Tooltip";
import { Activity, ArrowUpRight, CalendarClock, CornerDownRight, FileText, Inbox, Layers, Lock, Mail, Timer, X, ZoomIn, ZoomOut } from "lucide-react";
import { memo, useEffect, useRef, useState } from "react";
import type { TileSize } from "./atlas/tiledLayout";
import type { AtlasDensity } from "./atlas/atlasViewport";
import { StepMark, stepStatusLabel } from "./taskDetail/ExecutionPlan";
import { hasStepEstimate } from "./taskDetail/planSegments";
import { CardUsage, TokenBar } from "./taskDetail/TokenUsage";
import { BlockingTask, LastRound, ProgressMeter, RecentStep, StepTiming } from "./CardReport";
import { CardOutputs, CardPullRequests } from "./CardOutputs";
import { TaskCardStatus } from "./StatusBadge";
import { HarnessGlyph, harnessName } from "./workers/WorkerInventory";
import { DEPENDENCY_LABELS, formatCount, formatDuration, formatRoundStepCounts, formatTimestamp, slotLabel, taskStateMeta } from "../format";
import { useDispatchFacts } from "../state/DispatchContext";
import { age, liveActiveMs, minutes, pressure, reviewerTags, silence } from "../model/dispatch";
import { workerLabel } from "../model/workerPresence";
import { tokenCount } from "../model/triage";
import type { TaskPresentation } from "../model/taskPresentation";
import { useTaskCardFacts } from "../state/TaskCardFacts";

/** `detail` is the direct By Worker live-card mode; `densityFor` never returns it. */
type TaskCardDensity = AtlasDensity | "detail";

export interface TaskCardProps {
  readonly presentation: TaskPresentation;
  readonly tileSize?: TileSize;
  readonly summaryOnly?: boolean;
  readonly compactRun?: boolean;
  readonly onZoom?: () => void;
  readonly zoomed?: boolean;
  /** A known Slot id, shown as one compact token (By Worker lanes only). */
  readonly slot?: string | null;
  /** Presentational distribution; the surface owns fonts and card height. */
  readonly density?: TaskCardDensity;
  readonly suppressResult?: boolean;
}

/** Facts for the interactive wrapper's accessible name, in reading order. */
export function taskCardAriaParts(
  presentation: TaskPresentation,
  extras: {
    readonly descendants?: number;
    readonly descendantFinished?: number;
    readonly dependencies?: number;
    readonly slotLabel?: string | null;
  } = {},
): string[] {
  const parts = [presentation.title, presentation.statusLabel];
  if (presentation.priority !== "normal") parts.push(`${presentation.priority} priority`);
  if (presentation.handle) {
    parts.push(`@${presentation.handle}`);
  }
  if (extras.descendants !== undefined && extras.descendants > 0) {
    parts.push(`${formatCount(extras.descendants)} ${extras.descendants === 1 ? "descendant" : "descendants"}`);
  }
  if (extras.descendantFinished !== undefined && extras.descendants !== undefined && extras.descendants > 0) {
    parts.push(`${formatCount(extras.descendantFinished)} finished`);
  }
  if (extras.dependencies !== undefined && extras.dependencies > 0) {
    parts.push(`${formatCount(extras.dependencies)} ${extras.dependencies === 1 ? "dependency" : "dependencies"}`);
  }
  if (presentation.signal.ariaText !== presentation.statusLabel) {
    parts.push(presentation.signal.ariaText);
  }
  if (presentation.worker.kind === "assigned") {
    parts.push(presentation.worker.title);
  } else if (presentation.worker.kind === "preferred") {
    parts.push(`Preferred Worker ${presentation.worker.label}, not assigned`);
  } else if (presentation.worker.kind === "unclaimed" && !presentation.routingPending) {
    parts.push("Unclaimed");
  }
  if (presentation.executorKind) {
    parts.push(`${presentation.executorPreferred ? "Preferred Harness" : "Harness"} ${harnessName(presentation.executorKind)}`);
  }
  if (presentation.runModel) parts.push(`Model ${presentation.runModel}`);
  if (presentation.roundNumber !== null) parts.push(`Round ${presentation.roundNumber}`);
  else if (presentation.observedRounds > 1) parts.push(`${presentation.observedRounds} rounds`);
  const tokens = tokenCount(presentation.usage);
  if (tokens !== null) parts.push(`${formatCount(tokens)} reported tokens`);
  const plan = presentation.currentPlan;
  if (plan) {
    parts.push(plan.knownSteps ? `${plan.completedSteps} of ${plan.knownSteps} steps this round` : "No steps reported this round");
    if (presentation.currentStep) parts.push(presentation.currentStep);
  }
  if (extras.slotLabel) {
    parts.push(extras.slotLabel);
  }
  parts.push(`Updated ${presentation.relativeTime}`);
  return parts;
}

function isSameVendorRuntime(executorKind: string, runModel: string): boolean {
  const family = modelFamily(runModel);
  return (
    (executorKind === "claude" && family === "claude") ||
    (executorKind === "codex" && family === "openai")
  );
}

/** A card keeps the runtime pair together, separate from the assigned Worker. */
export function CardRuntime({ model }: { model: TaskPresentation }) {
  const { executorKind, executorPreferred, runModel } = model;
  if (!executorKind) return <ModelGlyph model={runModel} />;
  const name = harnessName(executorKind);
  const label = `${executorPreferred ? "Preferred harness" : "Harness"} · ${name}`;
  const trimmedModel = runModel?.trim() ?? "";
  const paired = !executorPreferred && !!trimmedModel;
  const sameVendor = paired && isSameVendorRuntime(executorKind, trimmedModel);
  const harness = (
    <span className="triage-executor" role="img" aria-label={sameVendor ? `${label} · Model · ${trimmedModel}` : label} title={paired ? undefined : label}>
      {executorPreferred && <span className="triage-preference">Pref</span>}
      <HarnessGlyph kind={executorKind} />
      {!paired && <span className="triage-harness-name" aria-hidden><span>{name}</span></span>}
    </span>
  );
  return (
    <Tooltip label={<span className="runtime-key"><span>{executorPreferred ? "Preferred harness" : "Harness"}</span><strong>{name}</strong>
      {paired && <><span>Model</span><strong>{trimmedModel}</strong></>}</span>}>
      <span className="card-runtime" data-harness={executorKind} data-same-vendor={sameVendor || undefined}>
        {paired && !sameVendor ? <>
          <span className="card-runtime-reveal">{harness}</span>
          <ModelGlyph model={trimmedModel} />
          <span className="card-runtime-dock" aria-hidden />
        </> : harness}
      </span>
    </Tooltip>
  );
}

function RoundNumber({ model }: { model: TaskPresentation }) {
  if (model.status !== "running" || model.kind !== "execution" || model.roundNumber == null) return null;
  return <span className="card-round-number tabular" title={`Current round ${model.roundNumber}`}>R{model.roundNumber}</span>;
}

function ActivityPulse({ model }: { model: TaskPresentation }) {
  const sample = useDispatchFacts().observations.get(model.id);
  if (model.status !== "running" || !sample?.activity?.length) return null;
  const bins = Array.from({ length: 8 }, () => ({ count: 0, error: false }));
  const quiet = sample.last && model.nowMs - sample.last.time > 180000;
  for (const [seq, time] of sample.activity) {
    const bin = bins[7 - Math.floor((model.nowMs - time) / 30000)];
    if (!bin) continue;
    bin.count++;
    if (sample.toolErrors?.has(seq)) bin.error = true;
  }
  const peak = Math.max(1, ...bins.map(b => b.count));
  const label = `Recent activity · 30s intervals · ${bins.map(b => b.count).join(" / ")} events (last 100 reports)`;
  return <span className="activity-pulse" role="img" title={label} aria-label={label} data-quiet={quiet || undefined}>
    {bins.map((bin, i) => <i key={i} data-error={bin.error || undefined} style={{ height: `${Math.ceil(16 * bin.count / peak)}px` }} />)}
  </span>;
}

function RoundCount({ count, id }: { count: number; id: string }) {
  const sample = useDispatchFacts().observations.get(id);
  const high = count >= 6 || pressure(sample?.rounds);
  return (
    <span className="triage-rounds" data-heavy={high || undefined} title={high ? "Check context pressure · Consider rotating this Task" : "Observed rounds"}>
      <Layers aria-hidden />{count}<span className="visually-hidden"> rounds</span>
    </span>
  );
}

/** The open Round and the cross-Round Snapshot counts are different scopes. */
export function CardPlan({ model: m, slotShown, expanded, roomy }: {
  model: TaskPresentation; slotShown?: boolean; expanded?: boolean; roomy?: boolean;
}) {
  const { currentPlan, progress, roundNumber, signal } = m;
  const { observations, estimates, byId, prs, reviews, tasks } = useDispatchFacts();
  const { workers, factsById } = useTaskCardFacts();
  const sample = observations.get(m.id);
  const eta = m.status === "running" && currentPlan?.knownSteps ? estimates.get(m.id)?.finish : undefined;
  const last = sample?.rounds?.at(-1);
  const idleMs = m.status === "idle" && last?.endedAtMs && last.number === m.observedRounds ? m.nowMs - last.endedAtMs : null;
  const task = byId.get(m.id);
  const standby = m.status === "idle" && reviewerTags(factsById.get(m.id)?.tags);
  const awaiting = !standby && idleMs != null && prs.get(m.id)?.some(key => reviews.get(key)?.label.endsWith("reviewing"));
  const reviewer = awaiting && workers.find(w => w.online && !w.revoked && w.approval === "approved" &&
    w.inventory?.slots && w.activeTasks >= w.inventory.slots && tasks.some(t => t.claimedWorkerId === w.workerId &&
      t.status === "running" && t.spaceId === task?.spaceId && reviewerTags(factsById.get(t.id)?.tags)));
  const waiting = idleMs != null && idleMs >= 0
    ? `${standby ? "Standby" : "Idle"} ${age(idleMs)}${awaiting ? " · awaiting review" : ""}${reviewer ? ` · ${workerLabel(reviewer)} ${reviewer.activeTasks}/${reviewer.inventory!.slots} full` : ""}`
    : standby ? "Standby" : null;
  const { knownSteps, completedSteps } = currentPlan ?? progress;
  const total = !currentPlan && m.observedRounds > 1;
  const label = currentPlan ? `Round ${roundNumber} steps` : "Reported steps across rounds";
  const idle = m.status === "idle";
  const stale = signal.tone === "stale";
  const occupancy = slotShown ? (knownSteps ? null : "Between rounds") : `${slotLabel(m.worker.slotId) ?? "Slot"} occupied`;
  const idleNote = reviewer && idleMs != null && !slotShown && !expanded
    ? `Idle ${age(idleMs)} · review ${reviewer.activeTasks}/${reviewer.inventory!.slots} full`
    : waiting ?? occupancy;
  const note = stale ? (idle && m.worker.online === false ? occupancy : signal.text)
    : idle ? idleNote : currentPlan?.focus;
  const missing = roundNumber == null ? "Running" : `Round ${roundNumber} · running`;
  const recent = roomy && !stale && currentPlan?.recent;
  const room = (currentPlan?.note && !roomy ? 1 : 3) - Number(m.downstreamTasks.length > 0) - Number(!!recent);
  const remaining = expanded && !stale ? currentPlan?.remaining.slice(0, room) : undefined;
  return (
    <span className="triage-plan triage-progress" title={signal.ariaText}>
      {note && (
        <span className="triage-focus" data-waiting={!stale && !standby && idleMs != null && idleMs > 900000 || undefined} data-stale={stale || undefined}>
          <span className="truncate" title={waiting ?? (idle && !stale ? signal.ariaText : note)}>{note}</span>
          {!stale && currentPlan && currentPlan.additional > 0 && ` +${currentPlan.additional}`}
          {expanded && !stale && currentPlan && <StepTiming plan={currentPlan} nowMs={m.nowMs} />}
        </span>
      )}
      {(expanded || slotShown) && !stale && currentPlan?.note && <span className="triage-note">{currentPlan.note}</span>}
      <span className="triage-line tabular">
        {m.observedRounds > 1 && m.roundNumber == null && (knownSteps > 0 || idle) && <RoundCount id={m.id} count={m.observedRounds} />}
        {knownSteps > 0 ? (
          <>
            <ProgressMeter completed={completedSteps} known={knownSteps} label={label} weighted={currentPlan?.weighted} nowMs={m.nowMs} />
            <span title={label}>{completedSteps}/{knownSteps}{total ? " total" : <span className="visually-hidden"> steps</span>}</span>
          </>
        ) : !note && (
          <span className="truncate">{m.status === "running" ? missing : m.stateFacts?.detail}</span>
        )}
        {!stale && eta && <span className="card-eta" title="Estimate from current Round pace and available Space Round durations. Excludes queue and review delays.">~{minutes(eta)} left</span>}
        {expanded && !eta && !stale && currentPlan && !knownSteps && currentPlan.startedAtMs <= m.nowMs && (
          <span className="card-round-age tabular" title="Time in the current round">This round · {formatDuration(currentPlan.startedAtMs, m.nowMs)}</span>
        )}
      </span>
      {recent && <RecentStep step={recent} />}
      {!roomy && remaining && remaining.length > 1 && remaining.some(hasStepEstimate) && (
        <span className="triage-estimates" aria-hidden>Est.</span>
      )}
      {remaining?.map(step => (
        <span key={step.index} className="triage-step-preview" data-status={step.status}
          title={`${stepStatusLabel(step.status)} · ${step.title}`}>
          <StepMark status={step.status} historical={false} />
          <span className="visually-hidden">{stepStatusLabel(step.status)} </span>
          <span className="truncate">{step.title}</span>
          {hasStepEstimate(step) && <span className="tabular">
            <span className={roomy || remaining.length > 1 ? "visually-hidden" : undefined}>Est. </span>
            {roomy && <span aria-hidden>≈</span>}{formatCount(step.estimateMin)}m
          </span>}
        </span>
      ))}
    </span>
  );
}

function CapabilityDiff({ model }: { model: TaskPresentation }) {
  return (
    <span className="triage-caps">
      {model.missingCapabilities.map(name => (
        <span key={name} className="triage-chip" data-missing title={`Missing capability · ${name}`}>
          <X size={12} aria-hidden />
          <span className="truncate">{name}</span>
        </span>
      ))}
    </span>
  );
}

export function PriorityMark({ priority }: Pick<TaskPresentation, "priority">) {
  if (priority !== "high" && priority !== "low") return null;
  return <span className="task-priority" data-priority={priority} title={`${priority} claim priority`}>
    {priority === "high" ? "↑ High" : "↓ Low"}
  </span>;
}

export function CardCopy({ id, handle }: { id: string; handle?: string | null }) {
  const [feedback, setFeedback] = useState("");
  const timer = useRef<number>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  return (
    <Tooltip label={handle ? `@${handle} · Copy Task ID · ${id}` : `Copy Task ID · ${id}`}>
        <button
          type="button"
          className="card-reference mono"
          data-long={handle && handle.length > 12 || undefined}
          aria-label="Copy ID"
          onPointerDown={event => event.stopPropagation()}
          onClick={async (event) => {
            event.stopPropagation();
            try {
              await navigator.clipboard.writeText(id);
              setFeedback("Copied");
            } catch {
              setFeedback("Failed");
            }
            clearTimeout(timer.current);
            timer.current = window.setTimeout(() => setFeedback(""), 1200);
          }}
        >
          <span className={handle ? "triage-handle" : undefined} aria-live="polite">{feedback || (handle ? `@${handle}` : `#${id.slice(-6)}`)}</span>
        </button>
    </Tooltip>
  );
}

function TriageBody({ model: m, density, suppressResult, summaryOnly, inboxSummaryByTask }: {
  model: TaskPresentation; density?: TaskCardDensity; suppressResult?: boolean; summaryOnly?: boolean;
  inboxSummaryByTask?: ReadonlyMap<string, InboxTaskSummary>;
}) {
  const expanded = density === "expanded";
  const forecast = useDispatchFacts().estimates.get(m.id);
  const result = expanded || density === "detail" ? m.resultPreview : m.resultExcerpt;
  const excerpt = m.status === "cancelled" && m.cancelReason ? m.cancelReason : m.promptExcerpt;
  const { signal } = m;
  // A group finished state is derived from children, so it never shows execution output.
  const status = m.kind === "execution" ? m.status : null;
  if (status === "draft") {
    return <>
      <div className="triage-line draft-trigger tabular" title={signal.ariaText}>
        <CalendarClock size={14} aria-hidden />
        <span className="truncate">{signal.text}</span>
      </div>
      {excerpt && <div className="triage-excerpt">{excerpt}</div>}
    </>;
  }
  if (status === "held" && signal.tone === "blocked") {
    const { blockers } = m;
    const limit = expanded ? 4 : 2;
    const single = blockers.length === 1;
    const shared = blockers.every(row => row.condition === blockers[0].condition) ? blockers[0]?.condition : null;
    const waiting = shared === "finished" ? (summaryOnly ? "Requires finish" : "Waiting for completion")
      : shared === "idle" ? (summaryOnly ? "Idle or finish" : "Waiting for idle or completion") : null;
    if (expanded && m.blockerDetail && !forecast?.unlock) {
      return <BlockingTask task={blockers[0]} detail={m.blockerDetail} nowMs={m.nowMs} />;
    }
    const hiddenPending = hiddenPendingBlockerCount(blockers, limit, inboxSummaryByTask);
    const hiddenPendingAria = hiddenPending > 0 ? hiddenPendingBlockerAria(hiddenPending) : null;
    return (
      <div className="triage-plan triage-blockers" title={signal.ariaText}>
        <div className="triage-line">
          <Lock size={12} aria-hidden />
          <span className="truncate">{waiting ?? (blockers.length > limit ? "Blocked" : signal.text)}</span>
          {blockers.length > limit && (
            <span className="triage-condition" title={hiddenPendingAria ?? undefined}>
              {hiddenPending ? `${limit}/${blockers.length} · ${hiddenPending} hidden pending` : `${limit} of ${blockers.length} shown`}
            </span>
          )}
          {!!forecast?.unlock && <span className="card-eta" title="Estimated time to unblock">
            {forecast.hops > 1 && `${forecast.hops} hops · `}~{minutes(forecast.unlock)}
          </span>}
        </div>
        {blockers.slice(0, limit).map(task => (
          <div className="triage-line" key={task.id} title={`${task.title} · Requires ${DEPENDENCY_LABELS[task.condition].toLowerCase()}`}>
            <span className={single && !expanded && !summaryOnly ? "line-clamp-2 wrap-anywhere font-medium" : "truncate"}>{task.title}</span>
            {!shared && <span className="triage-condition">
              {summaryOnly && task.condition === "idle" ? "Idle or finish" : DEPENDENCY_LABELS[task.condition]}
            </span>}
            {expanded && !!task.rounds?.knownSteps && (
              <span className="triage-blocker-progress tabular" title="Reported steps across rounds">
                {formatRoundStepCounts(task.rounds)}
              </span>
            )}
            <span>{taskStateMeta(task).label}</span>
          </div>
        ))}
      </div>
    );
  }
  return (
    <>
      {!suppressResult && <div className="triage-excerpt">{status === "finished" ? result : excerpt}</div>}
      {status === "finished" ? (
        <CardOutputs model={m} expanded={expanded} />
      ) : status === "queued" && !m.routingPending && m.missingCapabilities.length ? (
        <CapabilityDiff model={m} />
      ) : (
        <span className="truncate" title={signal.ariaText}>
          {signal.text}
        </span>
      )}
    </>
  );
}

function CardMetrics({ model: m, detailed, planShown }: { model: TaskPresentation; detailed: boolean; planShown: boolean }) {
  const dispatch = useDispatchFacts();
  const task = dispatch.byId.get(m.id);
  const sample = m.status === "running" && !!dispatch.observations.get(m.id)?.activity?.length;
  const usage = tokenCount(m.usage) !== null;
  const activeMs = task && liveActiveMs(task, dispatch.observations.get(m.id), m.nowMs);
  const activeTime = activeMs ? formatDuration(0, activeMs) : m.activeTime;
  const active = activeTime !== "—";
  const timeLabel = m.status === "finished" && m.activeTime === m.duration
    ? "Active time and recorded duration" : "Active time across rounds";
  const showRounds = !planShown && m.observedRounds > 1;
  const cumulative = detailed && m.currentPlan && m.observedRounds > 1 && m.progress.knownSteps > m.currentPlan.knownSteps;
  const events = detailed && m.activityCount > 0 && !(usage && cumulative) && !(sample && usage);
  if (!sample && !usage && !showRounds && !cumulative && (!detailed || (!active && !events))) return null;
  return (
    <div className="triage-metrics tabular">
      {cumulative && (
        <span title="Reported steps across all rounds">
          {m.progress.completedSteps}/{m.progress.knownSteps} total
        </span>
      )}
      {showRounds && <RoundCount id={m.id} count={m.observedRounds} />}
      {active && <span title={timeLabel}><Timer aria-hidden /><span className="visually-hidden">{timeLabel} </span>{activeTime}</span>}
      {events && <span title="Activity"><Activity aria-hidden />{formatCount(m.activityCount)}<span className="visually-hidden"> events</span></span>}
      <CardUsage usage={m.usage} activeMs={activeMs} />
      <ActivityPulse model={m} />
    </div>
  );
}

export const TaskCard = memo(function TaskCard({
  presentation: m,
  slot,
  density,
  summaryOnly,
  compactRun,
  tileSize,
  onZoom,
  zoomed,
  suppressResult,
}: TaskCardProps) {
  const { worker, downstreamTasks } = m;
  const ZoomIcon = zoomed ? ZoomOut : ZoomIn;
  const machineSlot = compactRun ? slotLabel(worker.slotId) : null;
  const expanded = density === "expanded";
  const detailed = expanded || density === "detail";
  const status = m.kind === "execution" ? m.status : null;
  const roomy = tileSize === "large";
  const quietRun = status === "running" && !m.currentPlan?.focus && !m.currentPlan?.remaining.length;
  const showContext = expanded && (status === "idle" || quietRun);
  const showRound = expanded && !!m.lastRound;
  const showResult = showContext || (status === "idle" && detailed && !!slot);
  const showOutputs = roomy && showContext && (m.totalArtifacts > 0 || m.links.length > 0);
  const showHistory = (status === "cancelled" || (summaryOnly && status === "finished")) && m.progress.knownSteps > 0;
  const planShown = showHistory || !!m.stateFacts;
  const showMetrics = m.kind === "execution" && density !== "compact" &&
    (status === "running" || detailed || tokenCount(m.usage) !== null || (!planShown && m.observedRounds > 1));
  const steps = !showHistory && m.progress.knownSteps > 0 && `${m.progress.completedSteps}/${m.progress.knownSteps} steps`;
  let facts: string | null = null;
  if (status === "finished") {
    const duration = showMetrics && m.activeTime === m.duration ? null : m.duration;
    facts = [steps, duration].filter(Boolean).join(" · ");
  }
  if (status === "cancelled" && showHistory) facts = m.signal.text;
  const { byId, pulses, estimates, inspect, observations } = useDispatchFacts();
  const readout = expanded && status === "running" && !tileSize && !!(m.currentPlan?.steps.length || observations.get(m.id)?.tools?.length);
  const task = byId.get(m.id);
  const source = task?.sourceTaskId;
  const impact = estimates.get(m.id)?.impact;
  const weight = impact ? <span className="unlock-weight" title="Downstream Tasks with a remaining dependency path"><span>Unlocks </span>{impact}</span> : null;
  const activity = status === "running" && task?.workerOnline ? silence(observations.get(m.id), m.nowMs) : undefined;
  const { inboxSummaryByTask, onOpenInboxForTask } = useTaskCardFacts();
  const inboxSummary = inboxSummaryByTask.get(m.id);
  const pendingDecisions = inboxSummary?.pendingDecisionCount ?? 0;
  const unreadNotices = inboxSummary?.unreadNoticeCount ?? 0;
  const decisionLabel = pendingDecisions > 0 && <>
    <span className="decision-text">{pendingDecisions === 1 ? "Decision" : `${pendingDecisions} decisions`}</span>
    <Inbox className="decision-icon" size={16} aria-hidden />
  </>;
  const openInbox = onOpenInboxForTask
    ? (event: React.MouseEvent) => {
        event.stopPropagation();
        onOpenInboxForTask(m.id);
      }
    : undefined;
  return (
    <div
      className="triage"
      data-compact-run={compactRun || undefined}
      data-density={density}
      data-reading={readout ? true : undefined}
      data-status={m.status}
      data-kind={m.kind}
      data-arrival={pulses.has(m.id) || undefined}
    >
      <div className="triage-head">
        <TaskCardStatus state={m} stale={m.signal.tone === "stale"} />
        {!compactRun && <RoundNumber model={m} />}
        <PriorityMark priority={m.priority} />
        {pendingDecisions > 0 && (
          openInbox ? (
            <button
              type="button"
              className="inbox-decision-pill inbox-card-action"
              data-state="pending"
              title={`${pendingDecisions} pending ${pendingDecisions === 1 ? "decision" : "decisions"} · Open in Inbox`}
              aria-label={`Open ${pendingDecisions} pending ${pendingDecisions === 1 ? "decision" : "decisions"} in Inbox`}
              onClick={openInbox}
            >
              {decisionLabel}
            </button>
          ) : (
            <span
              className="inbox-decision-pill"
              data-state="pending"
              title={`${pendingDecisions} pending ${pendingDecisions === 1 ? "decision" : "decisions"} in Inbox`}
            >
              {decisionLabel}
            </span>
          )
        )}
        {unreadNotices > 0 && (
          openInbox ? (
            <button
              type="button"
              className="inbox-unread-pill inbox-card-action"
              title={`${unreadNotices} unread Inbox ${unreadNotices === 1 ? "notice" : "notices"} · Open in Inbox`}
              aria-label={`Open ${unreadNotices} unread Inbox ${unreadNotices === 1 ? "notice" : "notices"}`}
              onClick={openInbox}
            >
              <Mail size={11} aria-hidden="true" />
              <span className="tabular">{unreadNotices}</span>
            </button>
          ) : (
            <span
              className="inbox-unread-pill"
              title={`${unreadNotices} unread Inbox ${unreadNotices === 1 ? "notice" : "notices"}`}
            >
              <Mail size={11} aria-hidden="true" />
              <span className="tabular">{unreadNotices}</span>
            </span>
          )
        )}
        {!compactRun && <span className="triage-agent">
          <CardRuntime model={m} />
          {!slot && worker.kind === "assigned" && worker.workerId && <WorkerMark id={worker.workerId} label={worker.label} osFamily={worker.osFamily} />}
          {!(status === "draft" && worker.kind === "unclaimed") && <span className="triage-owner truncate" title={worker.title} data-kind={worker.kind}>
            {slot ?? (m.routingPending ? "…" : worker.kind === "preferred" && !m.executorPreferred ? `Pref ${worker.label}` : worker.label)}
            {worker.kind === "assigned" && worker.online === false && m.signal.tone !== "stale" && " · offline"}
          </span>}
        </span>}
      </div>
      <div className="triage-title" title={m.title}>
        {m.title}
      </div>
      {compactRun && m.currentStep && <span className="triage-current-step truncate" title={m.currentStep}>
        {m.currentStep}
      </span>}
      {!compactRun && <div className="triage-body">
        {showHistory && !summaryOnly && (m.cancelReason || m.promptExcerpt) && (
          <div className="triage-excerpt">{m.cancelReason || m.promptExcerpt}</div>
        )}
        {readout ? <CardReadout model={m} /> : planShown
          ? <CardPlan model={m} slotShown={!!slot} expanded={expanded} roomy={roomy} />
          : <TriageBody model={m} density={density} suppressResult={suppressResult} summaryOnly={summaryOnly} inboxSummaryByTask={inboxSummaryByTask} />}
        {!readout && expanded && m.stateFacts && !!downstreamTasks.length && (
          <span className="triage-downstream-title truncate" title={downstreamTasks[0].title}>
            <CornerDownRight size={13} aria-hidden /> Blocks {downstreamTasks[0].title}
            {downstreamTasks.length > 1 && ` +${downstreamTasks.length - 1}`}
          </span>
        )}
        {showRound && <LastRound model={m} roomy={roomy} />}
        {!readout && showResult && !suppressResult && m.resultPreview && (
          <span className="triage-note"><FileText aria-label="Task Result" />{m.resultPreview}</span>
        )}
        {showOutputs && <CardOutputs model={m} expanded />}
        {roomy && quietRun && !m.resultPreview && !m.currentPlan?.knownSteps && !downstreamTasks.length &&
          m.usage && tokenCount(m.usage) !== null && <TokenBar usage={m.usage} compact />}
      </div>}
      {!compactRun && showMetrics && <CardMetrics model={m} detailed={detailed} planShown={planShown} />}
      <div className="triage-footer flex items-center gap-1 text-muted">
        <CardCopy id={m.id} handle={m.handle} />
        {!compactRun && !showOutputs && m.kind === "execution" && (status !== "finished" || summaryOnly) && (
          <CardPullRequests links={m.links} compactReview={!expanded} limit={expanded && !tileSize ? 4 : 1} />
        )}
        {!compactRun && source && inspect && <button type="button" className="retry-link truncate" onPointerDown={e => e.stopPropagation()}
          onClick={e => { e.stopPropagation(); inspect(source); }} title={source}>Retry of #{source.slice(-6)}</button>}
        {!compactRun && weight}
        {!compactRun && !weight && !expanded && !!downstreamTasks.length && m.stateFacts && (
          <span className="triage-downstream truncate" title={`Blocks: ${downstreamTasks.map(task => task.title).join(", ")}`}>
            <CornerDownRight size={12} aria-hidden /> {downstreamTasks.length}
          </span>
        )}
        {facts && <span className="truncate triage-footer-facts" title={status === "finished" && m.duration ? `Recorded duration · ${m.duration}` : facts}>
          {facts}
        </span>}
        <span className="triage-swap">
          {compactRun ? <span className="dock-machine" title={worker.title}>{worker.kind === "assigned" && <>
            <span className="truncate">{worker.label}</span>{machineSlot && <span> · {machineSlot}</span>}
          </>}</span> : activity ? (
            <span className="activity-age truncate" data-tone={activity.tone} title={activity.text}>
              <span className="age-long">{activity.text}</span>
              <span className="age-short">{activity.tone === "active" ? activity.elapsed : `${activity.tone} ${activity.elapsed}`}</span>
            </span>
          ) : <span title={formatTimestamp(m.updatedAtMs)}>
            <span className="age-long">{m.relativeTime}</span>
            <span className="age-short">{m.relativeTime.replace(/ ago$/, "").replace("just now", "now")}</span>
          </span>}
          <span className="triage-actions">
            {onZoom && <Tooltip label={zoomed ? "Fit overview" : "Zoom to task"}>
              <button type="button" className="triage-zoom" aria-label={zoomed ? "Fit overview" : `Zoom to ${m.title}`}
                onClick={event => { event.stopPropagation(); onZoom(); }}>
                <ZoomIcon size={15} aria-hidden />
              </button>
            </Tooltip>}
            <Tooltip label="Open workbench">
              <button className="open-label whitespace-nowrap" type="button" tabIndex={-1} aria-label="Open workbench">
                {onZoom ? null : "Open"} <ArrowUpRight size={onZoom ? 16 : 12} />
              </button>
            </Tooltip>
          </span>
        </span>
      </div>
    </div>
  );
});
