import { Activity, CalendarClock, Lock, Timer } from "lucide-react";
import type { InboxTaskSummary } from "../../api/types";
import { DEPENDENCY_LABELS, formatCount, formatDuration, formatRoundStepCounts, taskStateMeta } from "../../format";
import { liveActiveMs, minutes } from "../../model/dispatch";
import type { TaskPresentation } from "../../model/taskPresentation";
import { tokenCount } from "../../model/triage";
import { useDispatchFacts } from "../../state/DispatchContext";
import type { AtlasDensity } from "../atlas/atlasViewport";
import { hiddenPendingBlockerAria, hiddenPendingBlockerCount } from "../atlas/blockerSample";
import { CardOutputs } from "../CardOutputs";
import { BlockingTask } from "../CardReport";
import { CardUsage } from "../taskDetail/TokenUsage";
import { ActivityPulse, RoundCount } from "./CardPlan";
import { CapabilityDiff } from "./CardRuntime";

export type TaskCardDensity = AtlasDensity | "detail";

export function TriageBody({ model: m, density, suppressResult, summaryOnly, inboxSummaryByTask }: {
  model: TaskPresentation; density?: TaskCardDensity; suppressResult?: boolean; summaryOnly?: boolean;
  inboxSummaryByTask?: ReadonlyMap<string, InboxTaskSummary>;
}) {
  const expanded = density === "expanded";
  const dispatch = useDispatchFacts();
  const forecast = dispatch.estimates.get(m.id);
  const inspect = dispatch.inspect;
  const result = expanded || density === "detail" ? m.resultPreview : m.resultExcerpt;
  const excerpt = m.status === "cancelled" && m.cancelReason ? m.cancelReason : m.promptExcerpt;
  const { signal } = m;
  const status = m.status;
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
        {blockers.slice(0, limit).map(task => {
          const content = (
            <>
              <span className={single && !expanded && !summaryOnly ? "line-clamp-2 wrap-anywhere font-medium" : "truncate"}>{task.title}</span>
              {!shared && <span className="triage-condition">
                {summaryOnly && task.condition === "idle" ? "Idle or finish" : DEPENDENCY_LABELS[task.condition]}
              </span>}
              {expanded && !!task.rounds?.knownSteps && (
                <span className="triage-blocker-progress tabular" title="Reported steps across rounds">
                  {formatRoundStepCounts(task.rounds)}
                </span>
              )}
              <span>{taskStateMeta(task.status).label}</span>
            </>
          );
          if (inspect) {
            return (
              <button
                type="button"
                className="triage-line border-0 bg-transparent p-0 text-left w-full cursor-pointer hover:text-accent"
                key={task.id}
                title={`${task.title} · Requires ${DEPENDENCY_LABELS[task.condition].toLowerCase()}`}
                onPointerDown={e => e.stopPropagation()}
                onClick={e => {
                  e.stopPropagation();
                  inspect(task.id);
                }}
              >
                {content}
              </button>
            );
          }
          return (
            <div className="triage-line" key={task.id} title={`${task.title} · Requires ${DEPENDENCY_LABELS[task.condition].toLowerCase()}`}>
              {content}
            </div>
          );
        })}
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
      ) : signal.text !== m.statusLabel && (
        <span className="truncate" title={signal.ariaText}>
          {signal.text}
        </span>
      )}
    </>
  );
}

export function CardMetrics({ model: m, detailed, planShown }: { model: TaskPresentation; detailed: boolean; planShown: boolean }) {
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
      <ActivityPulse model={m} />
      {cumulative && (
        <span title="Reported steps across all rounds">
          {formatCount(m.progress.completedSteps)}/{formatCount(m.progress.knownSteps)} total
        </span>
      )}
      {showRounds && <RoundCount id={m.id} count={m.observedRounds} />}
      {active && <span title={timeLabel}><Timer aria-hidden /><span className="visually-hidden">{timeLabel} </span>{activeTime}</span>}
      {events && <span title="Activity"><Activity aria-hidden />{formatCount(m.activityCount)}<span className="visually-hidden"> events</span></span>}
      <CardUsage usage={m.usage} activeMs={activeMs} />
    </div>
  );
}
