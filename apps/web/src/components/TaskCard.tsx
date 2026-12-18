import { WorkerMark } from "./workers/WorkerMark";
import { ModelGlyph, modelFamily } from "./workers/ModelGlyph";
import { Tooltip } from "../shared/ui/Tooltip";
import { Activity, ArrowUpRight, CalendarClock, Check, Copy, CornerDownRight, FileText, Layers, Lock, Mail, Timer, X, ZoomIn, ZoomOut } from "lucide-react";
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
import { tokenCount } from "../model/triage";
import type { TaskPresentation } from "../model/taskPresentation";
import { useTaskCardFacts } from "../state/TaskCardFacts";

export interface TaskCardProps {
  readonly presentation: TaskPresentation;
  readonly tileSize?: TileSize;
  readonly summaryOnly?: boolean;
  readonly onZoom?: () => void;
  readonly zoomed?: boolean;
  /** A known Slot id, shown as one compact token (By Worker lanes only). */
  readonly slot?: string | null;
  /** Presentational distribution; the surface owns fonts and card height. */
  readonly density?: AtlasDensity;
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
    if (plan.focus) parts.push(plan.focus);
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
  if (!paired) return <>{harness}<ModelGlyph model={runModel} /></>;
  return (
    <Tooltip label={
      <span className="runtime-key">
        <span>Harness</span><strong>{name}</strong>
        <span>Model</span><strong>{trimmedModel}</strong>
      </span>
    }>
      {sameVendor ? (
        <span className="card-runtime" data-harness={executorKind} data-same-vendor="true">
          {harness}
        </span>
      ) : (
        <span className="card-runtime" data-harness={executorKind}>
          <span className="card-runtime-reveal">
            <span className="card-runtime-cap">{harness}</span>
          </span>
          <span className="card-runtime-model">
            <ModelGlyph model={trimmedModel} />
            <span className="card-runtime-dock" aria-hidden />
          </span>
        </span>
      )}
    </Tooltip>
  );
}

function RoundCount({ count }: { count: number }) {
  return (
    <span className="triage-rounds" title="Observed rounds">
      <Layers aria-hidden />{count}<span className="visually-hidden"> rounds</span>
    </span>
  );
}

/** The open Round and the cross-Round Snapshot counts are different scopes. */
export function CardPlan({ model: m, slotShown, expanded, roomy }: {
  model: TaskPresentation; slotShown?: boolean; expanded?: boolean; roomy?: boolean;
}) {
  const { currentPlan, progress, roundNumber, signal } = m;
  const { knownSteps, completedSteps } = currentPlan ?? progress;
  const total = !currentPlan && m.observedRounds > 1;
  const label = currentPlan ? `Round ${roundNumber} steps` : "Reported steps across rounds";
  const idle = m.status === "idle";
  const stale = signal.tone === "stale";
  const occupancy = slotShown ? (knownSteps ? null : "Between rounds") : `${slotLabel(m.worker.slotId) ?? "Slot"} occupied`;
  const note = stale ? signal.text : idle ? occupancy : currentPlan?.focus;
  const missing = currentPlan && m.observedRounds > 1 ? "No steps reported this round" : "No steps reported";
  const recent = roomy && !stale && currentPlan?.recent;
  const room = (currentPlan?.note && !roomy ? 1 : 3) - Number(m.downstreamTasks.length > 0) - Number(!!recent);
  const remaining = expanded && !stale ? currentPlan?.remaining.slice(0, room) : undefined;
  return (
    <span className="triage-plan triage-progress" title={signal.ariaText}>
      {note && (
        <span className="triage-focus" data-stale={stale || undefined}>
          <span className="truncate" title={idle && !stale ? signal.ariaText : note}>{note}</span>
          {!stale && currentPlan && currentPlan.additional > 0 && ` +${currentPlan.additional}`}
          {expanded && !stale && currentPlan && <StepTiming plan={currentPlan} nowMs={m.nowMs} />}
        </span>
      )}
      {(expanded || slotShown) && !stale && currentPlan?.note && <span className="triage-note">{currentPlan.note}</span>}
      <span className="triage-line tabular">
        {m.observedRounds > 1 && <RoundCount count={m.observedRounds} />}
        {knownSteps > 0 ? (
          <>
            <ProgressMeter completed={completedSteps} known={knownSteps} label={label} />
            <span title={label}>{completedSteps}/{knownSteps}{total ? " total" : <span className="visually-hidden"> steps</span>}</span>
          </>
        ) : !note && (
          <span className="truncate">{m.status === "running" ? missing : m.stateFacts?.detail}</span>
        )}
        {expanded && !stale && currentPlan && !knownSteps && currentPlan.startedAtMs <= m.nowMs && (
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

function CardCopy({ id, handle }: { id: string; handle?: string | null }) {
  const [feedback, setFeedback] = useState("");
  const timer = useRef<number>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  return (
    <span className="triage-swap">
      <span className={handle ? "mono triage-handle" : "mono"} title={handle ? `@${handle} · #${id.slice(-6)}` : undefined}>
        {handle ? `@${handle}` : `#${id.slice(-6)}`}
      </span>
      <Tooltip label={handle ? `Copy ID · @${handle}` : "Copy ID"}>
        <button
          type="button"
          aria-label="Copy ID"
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
          {feedback === "Copied" ? <Check size={13} /> : <Copy size={13} />}
          <span aria-live="polite">{feedback}</span>
        </button>
      </Tooltip>
    </span>
  );
}

function TriageBody({ model: m, density }: { model: TaskPresentation; density?: AtlasDensity }) {
  const expanded = density === "expanded";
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
    if (expanded && m.blockerDetail) {
      return <BlockingTask task={blockers[0]} detail={m.blockerDetail} nowMs={m.nowMs} />;
    }
    return (
      <div className="triage-plan triage-blockers" title={signal.ariaText}>
        <div className="triage-line">
          <Lock size={12} aria-hidden />
          <span className="truncate">{blockers.length === 1 ? "Blocked by 1 task" : signal.text}</span>
        </div>
        {blockers.slice(0, expanded ? 4 : 2).map(task => (
          <div className="triage-line" key={task.id} title={`${task.title} · Requires ${DEPENDENCY_LABELS[task.condition].toLowerCase()}`}>
            <span className="truncate">{task.title}</span>
            {expanded && <span className="triage-condition">{DEPENDENCY_LABELS[task.condition]}</span>}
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
      <div className="triage-excerpt">{status === "finished" ? result : excerpt}</div>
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
  const usage = tokenCount(m.usage) !== null;
  const active = m.activeTime !== "—";
  const timeLabel = m.status === "finished" && m.activeTime === m.duration
    ? "Active time and recorded duration" : "Active time across rounds";
  const showRounds = !planShown && m.observedRounds > 1;
  const cumulative = detailed && m.currentPlan && m.observedRounds > 1 && m.progress.knownSteps > m.currentPlan.knownSteps;
  const events = detailed && m.activityCount > 0 && !(usage && cumulative);
  if (!active && !events && !showRounds && !cumulative && !usage) return null;
  return (
    <div className="triage-metrics tabular">
      {cumulative && (
        <span title="Reported steps across all rounds">
          {m.progress.completedSteps}/{m.progress.knownSteps} total
        </span>
      )}
      {showRounds && <RoundCount count={m.observedRounds} />}
      {active && <span title={timeLabel}><Timer aria-hidden /><span className="visually-hidden">{timeLabel} </span>{m.activeTime}</span>}
      {events && <span title="Activity"><Activity aria-hidden />{formatCount(m.activityCount)}<span className="visually-hidden"> events</span></span>}
      <CardUsage usage={m.usage} />
    </div>
  );
}

export const TaskCard = memo(function TaskCard({
  presentation: m,
  slot,
  density,
  summaryOnly,
  tileSize,
  onZoom,
  zoomed,
}: TaskCardProps) {
  const { worker, downstreamTasks } = m;
  const ZoomIcon = zoomed ? ZoomOut : ZoomIn;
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
    (detailed || tokenCount(m.usage) !== null || (!planShown && m.observedRounds > 1));
  const steps = !showHistory && m.progress.knownSteps > 0 && `${m.progress.completedSteps}/${m.progress.knownSteps} steps`;
  let facts: string | null = null;
  if (status === "finished") {
    const duration = showMetrics && m.activeTime === m.duration ? null : m.duration;
    facts = [steps, duration].filter(Boolean).join(" · ");
  }
  if (status === "cancelled" && showHistory) facts = m.signal.text;
  if (status === "held") facts = m.requiredCapabilities[0];
  const { inboxSummaryByTask, onOpenInboxForTask } = useTaskCardFacts();
  const inboxSummary = inboxSummaryByTask.get(m.id);
  const pendingDecisions = inboxSummary?.pendingDecisionCount ?? 0;
  const unreadNotices = inboxSummary?.unreadNoticeCount ?? 0;
  const openInbox = onOpenInboxForTask
    ? (event: React.MouseEvent) => {
        event.stopPropagation();
        onOpenInboxForTask(m.id);
      }
    : undefined;
  return (
    <div
      className="triage flex min-w-0 flex-1 flex-col text-secondary"
      data-density={density}
      data-status={m.status}
      data-kind={m.kind}
    >
      <div className="triage-head">
        <TaskCardStatus state={m} stale={m.signal.tone === "stale"} />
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
              {pendingDecisions === 1 ? "Decision" : `${pendingDecisions} decisions`}
            </button>
          ) : (
            <span
              className="inbox-decision-pill"
              data-state="pending"
              title={`${pendingDecisions} pending ${pendingDecisions === 1 ? "decision" : "decisions"} in Inbox`}
            >
              {pendingDecisions === 1 ? "Decision" : `${pendingDecisions} decisions`}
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
        <span className="triage-agent">
          <CardRuntime model={m} />
          {!slot && worker.kind === "assigned" && worker.workerId && <WorkerMark id={worker.workerId} label={worker.label} osFamily={worker.osFamily} />}
          {!(status === "draft" && worker.kind === "unclaimed") && <span className="triage-owner truncate" title={worker.title} data-kind={worker.kind}>
            {slot ?? (m.routingPending ? "…" : worker.kind === "preferred" && !m.executorPreferred ? `Pref ${worker.label}` : worker.label)}
            {worker.kind === "assigned" && worker.online === false && " · offline"}
          </span>}
        </span>
      </div>
      <div className="triage-title" title={m.title}>
        {m.title}
      </div>
      <div className="triage-body">
        {showHistory && !summaryOnly && (m.cancelReason || m.promptExcerpt) && (
          <div className="triage-excerpt">{m.cancelReason || m.promptExcerpt}</div>
        )}
        {planShown
          ? <CardPlan model={m} slotShown={!!slot} expanded={expanded} roomy={roomy} />
          : <TriageBody model={m} density={density} />}
        {expanded && m.stateFacts && !!downstreamTasks.length && (
          <span className="triage-downstream-title truncate" title={downstreamTasks[0].title}>
            <CornerDownRight size={13} aria-hidden /> Blocks {downstreamTasks[0].title}
            {downstreamTasks.length > 1 && ` +${downstreamTasks.length - 1}`}
          </span>
        )}
        {showRound && <LastRound model={m} roomy={roomy} />}
        {showResult && m.resultPreview && (
          <span className="triage-note"><FileText aria-label="Task Result" />{m.resultPreview}</span>
        )}
        {showOutputs && <CardOutputs model={m} expanded />}
        {roomy && quietRun && !m.resultPreview && !m.currentPlan?.knownSteps && !downstreamTasks.length &&
          m.usage && tokenCount(m.usage) !== null && <TokenBar usage={m.usage} compact />}
      </div>
      {showMetrics && <CardMetrics model={m} detailed={detailed} planShown={planShown} />}
      <div className="triage-footer flex items-center gap-1 text-muted">
        <CardCopy id={m.id} handle={m.handle} />
        {!showOutputs && m.kind === "execution" && (status !== "finished" || summaryOnly) && (
          <CardPullRequests links={m.links} limit={summaryOnly ? 1 : expanded && !tileSize ? 4 : 2} />
        )}
        {!expanded && !!downstreamTasks.length && m.stateFacts && (
          <span className="triage-downstream truncate" title={`Blocks: ${downstreamTasks.map(task => task.title).join(", ")}`}>
            <CornerDownRight size={12} aria-hidden /> {downstreamTasks.length}
          </span>
        )}
        {facts && <span className="truncate" title={status === "finished" && m.duration ? `Recorded duration · ${m.duration}` : facts}>
          {facts}
        </span>}
        <span className="triage-swap">
          <span title={formatTimestamp(m.updatedAtMs)}>{m.relativeTime}</span>
          <span className="triage-actions">
            {onZoom && <Tooltip label={zoomed ? "Fit overview" : "Zoom to task"}>
              <button type="button" className="triage-zoom" aria-label={zoomed ? "Fit overview" : `Zoom to ${m.title}`}
                onClick={event => { event.stopPropagation(); onZoom(); }}>
                <ZoomIcon size={15} aria-hidden />
              </button>
            </Tooltip>}
            <Tooltip label="Open workbench">
              <button className="open-label" type="button" tabIndex={-1} aria-label="Open workbench">
                {onZoom ? null : "Open"} <ArrowUpRight size={onZoom ? 16 : 12} />
              </button>
            </Tooltip>
          </span>
        </span>
      </div>
    </div>
  );
});
