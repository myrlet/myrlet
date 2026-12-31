import { ArrowUpRight, CornerDownRight, FileText, Inbox, Mail, ZoomIn, ZoomOut } from "lucide-react";
import { memo, type MouseEvent } from "react";
import { formatTimestamp, slotLabel } from "../format";
import { silence } from "../model/dispatch";
import type { TaskPresentation } from "../model/taskPresentation";
import { tokenCount } from "../model/triage";
import { Tooltip } from "../shared/ui/Tooltip";
import {
  useDispatchInspect,
  useTaskDispatchById,
  useTaskEstimate,
  useTaskObservation,
  useTaskPulse,
} from "../state/DispatchContext";
import { useCardFactsSelector, useTaskInboxSummary } from "../state/TaskCardFacts";
import type { TileSize } from "./atlas/tiledLayout";
import { CardOutputs, CardPullRequests } from "./CardOutputs";
import { CardReadout } from "./CardReadout";
import { LastRound } from "./CardReport";
import { CardMetrics, TriageBody, type TaskCardDensity } from "./cards/CardBody";
import { CardPlan, RoundNumber } from "./cards/CardPlan";
import { CardCopy, CardRuntime, PriorityMark } from "./cards/CardRuntime";
import { taskCardAriaParts } from "./cards/taskCardAria";
import { deriveTaskCardLayout } from "./cards/taskCardLayout";
import { TaskCardStatus } from "./StatusBadge";
import { TokenBar } from "./taskDetail/TokenUsage";
import { WorkerMark } from "./workers/WorkerMark";

export { CardCopy, PriorityMark, taskCardAriaParts };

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
  const {
    expanded,
    detailed,
    roomy,
    quietRun,
    planShown,
    status,
    showRound,
    showResult,
    showOutputs,
    showHistory,
    showMetrics,
    facts,
  } = deriveTaskCardLayout({ model: m, density, tileSize, summaryOnly, slot });
  const task = useTaskDispatchById(m.id);
  const pulsed = useTaskPulse(m.id);
  const estimate = useTaskEstimate(m.id);
  const observation = useTaskObservation(m.id);
  const inspect = useDispatchInspect();
  const readout = expanded && status === "running" && !tileSize && !!(m.currentPlan?.steps.length || observation?.tools?.length);
  const source = task?.sourceTaskId;
  const impact = estimate?.impact;
  const weight = impact ? <span className="unlock-weight" title="Downstream Tasks with a remaining dependency path"><span>Unlocks </span>{impact}</span> : null;
  const activity = status === "running" && task?.workerOnline ? silence(observation, m.nowMs) : undefined;
  const inboxSummary = useTaskInboxSummary(m.id);
  const blockerInboxSummary = useCardFactsSelector((s) =>
    m.status === "held" && m.blockers.length > 0 ? s.inboxSummaryByTask : undefined,
  );
  const onOpenInboxForTask = useCardFactsSelector((s) => s.onOpenInboxForTask);
  const pendingDecisions = inboxSummary?.pendingDecisionCount ?? 0;
  const unreadNotices = inboxSummary?.unreadNoticeCount ?? 0;
  const decisionLabel = pendingDecisions > 0 && <>
    <span className="decision-text">{pendingDecisions === 1 ? "Decision" : `${pendingDecisions} decisions`}</span>
    <Inbox className="decision-icon" size={16} aria-hidden />
  </>;
  const openInbox = onOpenInboxForTask
    ? (event: MouseEvent) => {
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
      data-arrival={pulsed || undefined}
    >
      <div className="triage-head">
        <TaskCardStatus state={m.status} stale={m.signal.tone === "stale"} />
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
              onPointerDown={e => e.stopPropagation()}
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
              onPointerDown={e => e.stopPropagation()}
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
          : <TriageBody model={m} density={density} suppressResult={suppressResult} summaryOnly={summaryOnly} inboxSummaryByTask={blockerInboxSummary} />}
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
        {!compactRun && !showOutputs && (status !== "finished" || summaryOnly) && (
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
        {facts && <span className="truncate triage-footer-facts tabular text-right" title={status === "finished" && m.duration ? `Recorded duration · ${m.duration}` : facts}>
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
                onPointerDown={event => event.stopPropagation()}
                onClick={event => { event.stopPropagation(); onZoom(); }}>
                <ZoomIcon size={15} aria-hidden />
              </button>
            </Tooltip>}
            <span className="open-label whitespace-nowrap" aria-hidden="true">
              {onZoom ? null : "Open"} <ArrowUpRight size={onZoom ? 16 : 12} />
            </span>
          </span>
        </span>
      </div>
    </div>
  );
});
