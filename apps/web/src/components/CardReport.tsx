import { CornerDownRight, Lock, MessageSquare } from "lucide-react";
import { formatDuration, ROUND_END_REASON_LABELS, taskStateMeta } from "../format";
import type { TaskPresentation } from "../model/taskPresentation";
import type { CardRound } from "../model/triage";
import { StepMark } from "./taskDetail/ExecutionPlan";
import { hasStepEstimate, reportedStepDurationMs, stepPace } from "./taskDetail/planSegments";
import { CardUsage } from "./taskDetail/TokenUsage";

export function ProgressMeter({ completed, known, label, weighted, nowMs }: { completed: number; known: number; label: string; weighted?: CardRound["weighted"]; nowMs?: number }) {
  // One cell per reported step while they fit. A longer report uses a
  // continuous ratio rather than implying a shorter sequence of steps.
  const segments = known <= 24 ? known : 1;
  return (
    <span
      className="task-card-steps"
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={known}
      aria-valuenow={completed}
    >
      {Array.from({ length: segments }, (_, index) => {
        const step = known <= 24 ? weighted?.segments[index] : undefined;
        const fill = step ? Number(step.status === "done" || step.status === "skipped")
          : weighted?.ratio ?? Math.min(1, Math.max(0, (completed * segments) / known - index));
        const over = step?.status === "running" && step.startedAtMs != null && nowMs != null &&
          (step.endedAtMs ?? nowMs) - step.startedAtMs > step.estimateMin * 60000;
        return <span key={index} className="task-card-step" style={{ flexGrow: step?.estimateMin }}
          data-phase={over ? "overrun" : step?.status}><span style={{ transform: `scaleX(${fill})` }} /></span>;
      })}
    </span>
  );
}

export function StepTiming({ plan, nowMs }: { plan: CardRound; nowMs: number }) {
  const step = plan.timing;
  if (!step || step.status !== "running") return null;
  const { elapsedMin, isOverrun } = stepPace(step, nowMs);
  const estimate = hasStepEstimate(step) ? `≈${step.estimateMin}m` : null;
  const elapsed = elapsedMin === null || (step.startedAtMs ?? 0) > nowMs ? null : elapsedMin ? `${elapsedMin}m` : "<1m";
  if (!estimate && !elapsed) return null;
  return (
    <span className="card-step-time tabular" data-overrun={isOverrun || undefined}>
      {elapsed && <><span className="visually-hidden">Elapsed </span>{elapsed}</>}
      {elapsed && estimate && " / "}
      {estimate && <><span className="visually-hidden">Estimate </span>{estimate}</>}
    </span>
  );
}

export function RecentStep({ step }: { step: NonNullable<CardRound["recent"]> }) {
  return (
    <span className="triage-step-preview" data-status="done" title={`Done · ${step.title}`}>
      <StepMark status="done" historical />
      <span className="visually-hidden">Done </span>
      <span className="truncate">{step.title}</span>
      {reportedStepDurationMs(step) !== null && <span className="tabular">{formatDuration(step.startedAtMs, step.endedAtMs)}</span>}
    </span>
  );
}

/** A settled reply is separate from the Task's maintained Deliverable. */
export function LastRound({ model: m, roomy }: { model: TaskPresentation; roomy: boolean }) {
  const round = m.lastRound;
  if (!round?.settled) return null;
  const { reason, result, endedAtMs, usage } = round.settled;
  const reply = result && result !== m.resultPreview ? result : null;
  const exception = reason && reason !== "idle" ? ROUND_END_REASON_LABELS[reason] : null;
  const multiple = m.observedRounds > 1;
  if (!exception && !reply && !multiple && !round.recent) return null;
  return (
    <div className="card-round-summary">
      <div className="triage-line tabular">
        <MessageSquare size={13} aria-hidden />
        <strong>Last round</strong>
        {exception && <span className="card-round-exception">{exception}</span>}
        {multiple && endedAtMs >= round.startedAtMs && <span>{formatDuration(round.startedAtMs, endedAtMs)}</span>}
        {multiple && roomy && !exception && <CardUsage usage={usage} compact />}
      </div>
      {reply ? <span className="triage-note">{reply}</span> : round.recent && <RecentStep step={round.recent} />}
    </div>
  );
}

/** The progress and Worker here belong to the named prerequisite only. */
export function BlockingTask({ task, detail, nowMs }: {
  task: TaskPresentation["blockers"][number];
  detail: NonNullable<TaskPresentation["blockerDetail"]>;
  nowMs: number;
}) {
  const { plan, worker, waitingOn } = detail;
  const counts = plan ?? task.rounds;
  const label = plan ? "Prerequisite steps this round" : "Prerequisite steps across rounds";
  return (
    <div className="triage-plan card-prerequisite">
      <div className="triage-line"><Lock size={13} aria-hidden />
        {task.condition === "finished" ? "Waiting for completion" : "Waiting for idle or completion"}
      </div>
      <strong className="truncate" title={task.title}>{task.title}</strong>
      <div className="triage-line">
        <span>{taskStateMeta(task.status).label}</span>
        {worker && <span className="truncate">· {worker}</span>}
        {plan && <StepTiming plan={plan} nowMs={nowMs} />}
      </div>
      {counts && counts.knownSteps > 0 && (
        <div className="triage-line tabular">
          <ProgressMeter completed={counts.completedSteps} known={counts.knownSteps} label={label} />
          <span>{counts.completedSteps}/{counts.knownSteps}{!plan && (task.rounds?.observed ?? 0) > 1 && " total"}</span>
        </div>
      )}
      {plan?.focus && <span className="truncate" title={plan.focus}>{plan.focus}</span>}
      {plan?.note && <span className="triage-note">{plan.note}</span>}
      {waitingOn && <span className="truncate"><CornerDownRight size={13} aria-hidden /> Waiting on {waitingOn}</span>}
    </div>
  );
}
