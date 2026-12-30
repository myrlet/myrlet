import { useMemo } from "react";
import { Layers } from "lucide-react";
import { formatCount, formatDuration, slotLabel } from "../../format";
import { age, minutes, pressure, reviewerTags } from "../../model/dispatch";
import type { TaskPresentation } from "../../model/taskPresentation";
import { workerLabel } from "../../model/workerPresence";
import {
  useDispatchSelector,
  useTaskDispatchById,
  useTaskEstimate,
  useTaskObservation,
} from "../../state/DispatchContext";
import { useCardFactsSelector, useTaskCardFact } from "../../state/TaskCardFacts";
import { ProgressMeter, RecentStep, StepTiming } from "../CardReport";
import { StepMark, stepStatusLabel } from "../taskDetail/ExecutionPlan";
import { hasStepEstimate } from "../taskDetail/planSegments";

export function RoundNumber({ model }: { model: TaskPresentation }) {
  if (model.status !== "running" || model.roundNumber == null) return null;
  return <span className="card-round-number tabular" title={`Current round ${model.roundNumber}`}>R{model.roundNumber}</span>;
}

export function ActivityPulse({ model }: { model: TaskPresentation }) {
  const sample = useTaskObservation(model.id);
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
  return (
    <span className="activity-pulse" role="img" title={label} aria-label={label} data-quiet={quiet || undefined}>
      {bins.map((bin, i) => <i key={i} data-error={bin.error || undefined} style={{ height: `${Math.ceil(16 * bin.count / peak)}px` }} />)}
    </span>
  );
}

export function RoundCount({ count, id }: { count: number; id: string }) {
  const sample = useTaskObservation(id);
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
  const sample = useTaskObservation(m.id);
  const estimate = useTaskEstimate(m.id);
  const task = useTaskDispatchById(m.id);
  const taskPrs = useDispatchSelector((s) => s.prs.get(m.id));
  const reviews = useDispatchSelector((s) => s.reviews);
  const tasks = useDispatchSelector((s) => s.tasks);
  const workers = useCardFactsSelector((s) => s.workers);
  const ownFacts = useTaskCardFact(m.id);
  const factsById = useCardFactsSelector((s) => s.factsById);
  const eta = m.status === "running" && currentPlan?.knownSteps ? estimate?.finish : undefined;
  const last = sample?.rounds?.at(-1);
  const idleMs = m.status === "idle" && last?.endedAtMs && last.number === m.observedRounds ? m.nowMs - last.endedAtMs : null;
  const standby = m.status === "idle" && reviewerTags(ownFacts?.tags);
  const awaiting = !standby && idleMs != null && taskPrs?.some(key => reviews.get(key)?.label.endsWith("reviewing"));
  const reviewer = useMemo(() => {
    if (!awaiting) return undefined;
    return workers.find(w => w.online && !w.revoked && w.approval === "approved" &&
      w.inventory?.slots && w.activeTasks >= w.inventory.slots && tasks.some(t => t.claimedWorkerId === w.workerId &&
        t.status === "running" && t.spaceId === task?.spaceId && reviewerTags(factsById.get(t.id)?.tags)));
  }, [awaiting, workers, tasks, task?.spaceId, factsById]);
  const waiting = idleMs != null && idleMs >= 0
    ? `Idle ${age(idleMs)}${awaiting ? " · awaiting review" : ""}${reviewer ? ` · ${workerLabel(reviewer)} ${reviewer.activeTasks}/${reviewer.inventory!.slots} full` : ""}`
    : standby ? "Idle" : null;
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
        <span
          className="triage-focus"
          data-live={(m.status === "running" && !stale) || undefined}
          data-waiting={(!stale && !standby && idleMs != null && idleMs > 900000) || undefined}
          data-stale={stale || undefined}
        >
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
