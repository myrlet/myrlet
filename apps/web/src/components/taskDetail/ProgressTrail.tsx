import { ChevronRight } from "lucide-react";
import { useState } from "react";
import { formatDurationMs } from "../../format";
import type { CardRound } from "../../model/triage";
import { StepMark, stepStatusLabel } from "./ExecutionPlan";
import { hasStepEstimate, reportedStepDurationMs } from "./planSegments";

type Step = CardRound["steps"][number];
const unresolved = (step: Step) => step.status === "running" || step.status === "blocked";

/** A window around the reported work, not the first N steps or a guessed percentage. */
function stepWindow(steps: readonly Step[]) {
  if (steps.length <= 6) return [0, steps.length];
  const focus = steps.findIndex(unresolved);
  const pending = steps.findIndex(step => step.status === "pending");
  const lastFocus = steps.map((step, index) => unresolved(step) ? index : -1).reduce((last, index) => index > last ? index : last, -1);
  const anchor = focus >= 0 ? focus : pending >= 0 ? pending : steps.length - 1;
  const start = Math.max(0, anchor - 2);
  return [start, Math.min(steps.length, Math.max(start + 5, lastFocus + 1))];
}

function TrailStep({ step, historical }: { step: Step; historical: boolean }) {
  const actualMs = reportedStepDurationMs(step);
  const duration = formatDurationMs(actualMs);
  const estimateMs = hasStepEstimate(step) ? step.estimateMin * 60_000 : null;
  const ratio = estimateMs && actualMs != null ? actualMs / estimateMs : null;
  const overrun = ratio != null && ratio > 1.05;
  const status = `${historical ? "Last reported: " : ""}${stepStatusLabel(step.status)}`;
  const line = <>
    <span className="trail-mark" title={status}><StepMark status={step.status} historical={historical} /></span>
    <span className="trail-name"><span className="visually-hidden">{status}: </span>{step.title}</span>
    {duration && <span className="trail-time tabular" data-overrun={overrun || undefined}>{duration}</span>}
    {!duration && estimateMs != null && <span className="trail-time trail-est tabular">~{step.estimateMin}m</span>}
    {step.detail && <ChevronRight size={12} aria-hidden className="trail-chevron" />}
  </>;
  const pva = estimateMs != null && actualMs != null && (
    <div className="trail-pva" aria-hidden="true" title={`Actual ${duration} vs est. ${step.estimateMin}m`}>
      <span className="trail-pva-plan" />
      <span
        className="trail-pva-actual"
        data-overrun={overrun || undefined}
        style={{ width: `${Math.min(100, Math.round((actualMs / Math.max(estimateMs, actualMs)) * 100))}%` }}
      />
    </div>
  );
  return <li data-phase={step.status} data-focus={unresolved(step) || undefined}>
    {step.detail ? <details>
      <summary className="trail-line" title={step.title}>{line}</summary>
      {pva}
      <p className="trail-note">{step.detail}</p>
    </details> : <><div className="trail-line" title={step.title}>{line}</div>{pva}</>}
  </li>;
}

export function ProgressTrail({ plan, overview, onOpen }: {
  plan: CardRound; overview: boolean; onOpen: () => void;
}) {
  const [earlier, setEarlier] = useState(false);
  const [later, setLater] = useState(false);
  const { steps, number, knownSteps, completedSteps } = plan;
  const historical = !!plan.settled;
  const title = plan.focus ?? steps.find(unresolved)?.title;
  const [start, end] = stepWindow(steps);
  const remaining = steps.length - end;
  const count = `${completedSteps}/${knownSteps} steps`;
  const showList = overview && steps.length > 0;
  const visibleSteps = steps.slice(earlier ? 0 : start, later ? steps.length : end);
  const focusVisibleInList = showList && !!title && visibleSteps.some(step => step.title === title);
  const row = (step: Step) => <TrailStep key={step.index} step={step} historical={historical} />;
  return <section className="progress-trail" data-source-round={number} data-historical={historical || undefined}>
    <button type="button" className="trail-open" onClick={onOpen}
      aria-label={`Open Round ${number} plan${title ? ` · ${title}` : ""}`} aria-description={count}>
      <span>{historical ? `Round ${number} plan` : "Current plan"}</span>
      <span className="tabular">{count}</span><ChevronRight size={14} aria-hidden />
    </button>
    {title && !focusVisibleInList && (
      <p className="trail-focus">{title}{plan.additional > 0 && ` +${plan.additional}`}</p>
    )}
    {showList && <ol className="trail-list" aria-label={`Round ${number} reported steps`}>
      {start > 0 && <li className="trail-fold"><button type="button" aria-expanded={earlier} onClick={() => setEarlier(!earlier)}>
        <ChevronRight size={12} aria-hidden />{earlier ? "Hide" : "Show"} {start} earlier {start === 1 ? "step" : "steps"}
      </button></li>}
      {visibleSteps.map(row)}
      {remaining > 0 && <li className="trail-fold"><button type="button" aria-expanded={later} onClick={() => setLater(!later)}>
        <ChevronRight size={12} aria-hidden />{later ? "Hide" : "Show"} {remaining} later {remaining === 1 ? "step" : "steps"}
      </button></li>}
    </ol>}
  </section>;
}
