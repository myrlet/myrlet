/** Task lifecycle controls disclosure. Each checklist row reflects its Harness report. */

import type { MouseEvent } from "react";
import { AlertTriangle, Check, ChevronRight, Circle, LoaderCircle, Minus } from "lucide-react";

import type { ProgressStep, StepStatus, TaskStatus, ProgressSummary } from "../../api/types";
import { formatCount, formatDuration } from "../../format";
import { stepPace } from "../../model/triage";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { DetailSection } from "./DetailSection";
import { hasStepEstimate, reportedStepDurationMs } from "./planSegments";


function stepStatusLabel(status: StepStatus): string {
  switch (status) {
    case "pending":
      return "Pending";
    case "running":
      return "Running";
    case "blocked":
      return "Blocked";
    case "done":
      return "Done";
    case "skipped":
      return "Skipped";
  }
}

function StepMark({
  status,
  historical,
}: {
  readonly status: StepStatus;
  readonly historical: boolean;
}) {
  switch (status) {
    case "done":
      return <Check size={12} strokeWidth={2.25} aria-hidden="true" />;
    case "skipped":
      return <Minus size={12} strokeWidth={2.25} aria-hidden="true" />;
    case "blocked":
      return <AlertTriangle size={12} strokeWidth={1.75} aria-hidden="true" />;
    case "running":
      /* A terminal Task cannot still be running; keep the last reported mark
         static instead of showing a spinner that implies live work. */
      return historical ? (
        <Circle size={12} strokeWidth={1.75} aria-hidden="true" />
      ) : (
        <LoaderCircle className="overview-plan-running" size={13} strokeWidth={2.25} aria-hidden="true" />
      );
    case "pending":
      return <Circle size={12} strokeWidth={1.75} aria-hidden="true" />;
  }
}

/**
 * The step's own reported duration. Both stamps must exist and end no earlier
 * than start; zero is a real duration, so it renders as `0s`. Missing or
 * reversed stamps render nothing rather than a fabricated estimate.
 */
function stepDuration(
  step: Pick<ProgressStep, "startedAtMs" | "endedAtMs">,
): string | null {
  return reportedStepDurationMs(step) === null ? null : formatDuration(step.startedAtMs, step.endedAtMs);
}

function formatClock(ms: number): string {
  return new Date(ms).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

function StepCells({ step, historical }: { readonly step: ProgressStep; readonly historical: boolean }) {
  const hasEstimate = hasStepEstimate(step);
  const actual = stepDuration(step);
  const startedClock =
    step.startedAtMs != null && Number.isFinite(step.startedAtMs)
      ? new Date(step.startedAtMs).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
      : null;

  const primaryTime =
    actual !== null
      ? actual
      : step.status === "running" && startedClock !== null
        ? `${historical ? "Started" : "since"} ${startedClock}`
        : null;
  const estText = hasEstimate ? `Est. ${formatCount(step.estimateMin)}m` : null;

  const timeTitleParts: string[] = [];
  if (step.startedAtMs != null && Number.isFinite(step.startedAtMs)) {
    const start = formatClock(step.startedAtMs);
    const end =
      step.endedAtMs != null && Number.isFinite(step.endedAtMs)
        ? formatClock(step.endedAtMs)
        : null;
    timeTitleParts.push(end ? `${start} → ${end}` : `Started ${start}`);
  }
  if (actual !== null) timeTitleParts.push(`Actual ${actual}`);
  if (estText !== null) timeTitleParts.push(estText);

  return (
    <>
      <span className="overview-plan-mark" aria-hidden="true" title={stepStatusLabel(step.status)}>
        <StepMark status={step.status} historical={historical} />
      </span>
      <span className="overview-plan-title">
        {step.title}
      </span>
      <span
        className="overview-plan-duration tabular"
        data-actual={primaryTime !== null ? "true" : undefined}
        aria-hidden={(primaryTime === null && estText === null) || undefined}
        title={timeTitleParts.length > 0 ? timeTitleParts.join(" · ") : undefined}
      >
        {primaryTime !== null ? <span>{primaryTime}</span> : null}
        {primaryTime !== null && estText !== null ? (
          <span className="overview-plan-est-sep" aria-hidden="true"> / </span>
        ) : null}
        {estText !== null ? (
          <span className={primaryTime !== null ? "overview-plan-est-muted" : undefined}>
            {estText}
          </span>
        ) : null}
      </span>
    </>
  );
}

function StepRow({
  step,
  historical,
}: {
  readonly step: ProgressStep;
  readonly historical: boolean;
}) {
  const note = step.detail?.trim() ?? "";
  const duration = stepDuration(step);
  const status = step.status;
  const active = !historical && (status === "running" || status === "blocked");
  const { nowMs } = useTaskCardFacts();
  const pace = stepPace(step, nowMs ?? Date.now());
  const cells = <StepCells step={step} historical={historical} />;
  return <li className="overview-plan-step" tabIndex={-1} data-step-index={step.index} data-status={status} data-current={active || undefined}
    aria-label={`Step ${step.index}, ${step.title}, ${historical ? "last reported as " : ""}${stepStatusLabel(status)}`}>
    {note ? <details className="overview-plan-item" open={active}>
      <summary className="overview-plan-row">
        {cells}<ChevronRight className="overview-plan-chevron" size={12} aria-hidden="true" />
        <span className="visually-hidden">Step details</span>
      </summary>
      <div className="overview-plan-detail">
        <p>{note}</p>
        {duration !== null && <span className="tabular">Actual {duration}</span>}
      </div>
    </details> : <div className="overview-plan-row">{cells}</div>}
    {active && status === "running" && pace.elapsedMin != null && hasStepEstimate(step) && <div className="bench-pace">
      <span className="pace-track"><span style={{ width: `${Math.min(100, pace.elapsedMin / step.estimateMin * 100)}%` }} data-overrun={pace.isOverrun}>
        {pace.isOverrun && <span style={{ width: `${100 * step.estimateMin / pace.elapsedMin}%` }}/>}
      </span></span>
      <span className="pace-label mono" data-overrun={pace.isOverrun}>{pace.elapsedMin}m / est. {step.estimateMin}m</span>
    </div>}
  </li>;
}

function PlanStepList({
  steps,
  historical,
  foldPrefix,
}: {
  readonly foldPrefix: boolean;
  readonly steps: readonly ProgressStep[];
  readonly historical: boolean;
}) {
  const firstUnfinished = steps.findIndex(step => step.status !== "done" && step.status !== "skipped");
  const cut = foldPrefix && firstUnfinished >= 2 ? firstUnfinished : 0;
  const prefix = steps.slice(0, cut);
  const skipped = prefix.filter(step => step.status === "skipped").length;
  const total = prefix.every(hasStepEstimate) ? prefix.reduce((sum, step) => sum + step.estimateMin, 0) : null;
  const row = (step: ProgressStep) => <StepRow key={step.index} step={step} historical={historical} />;
  return <>
    {cut > 0 && <details className="plan-finished-prefix">
      <summary><Check size={13} aria-hidden="true" />
        <span>{cut - skipped} steps done{skipped > 0 && ` · ${skipped} skipped`}</span>
        {total !== null && <span className="tabular">Estimated total {formatCount(total)}m</span>}
        <ChevronRight className="prefix-chevron" size={12} aria-hidden="true" />
      </summary>
      <ol className="overview-plan" aria-label="Processed steps">{prefix.map(row)}</ol>
    </details>}
    <ol className="overview-plan" aria-label="Harness reported steps">{steps.slice(cut).map(row)}</ol>
  </>;
}

export function PlanSection({
  steps: reportedSteps,
  status,
  summary,
  live = true,
  signalText,
}: {
  readonly steps: readonly ProgressStep[] | null;
  readonly status: TaskStatus;
  readonly summary?: ProgressSummary | null;
  readonly live?: boolean;
  /** The shared queue signal, so the panel never restates a generic wait. */
  readonly signalText?: string;
}) {
  const waiting = status === "queued" || status === "held" ? signalText ?? null : null;
  if (!reportedSteps?.length) {
    const aggregate = reportedSteps === null && summary && summary.totalSteps > 0 ? summary : null;
    if (aggregate) {
      return (
        <DetailSection
          title="Execution plan"
          className="overview-plan-section"
          meta={
            <span className="overview-plan-section-counts tabular">
              {status !== "dispatched" && "Last reported · "}{aggregate.resolvedSteps}/{aggregate.totalSteps} completed
            </span>
          }
        >
          <progress
            className="plan-meter"
            aria-label="Harness-reported step progress"
            max={aggregate.totalSteps}
            value={aggregate.resolvedSteps}
          />
        </DetailSection>
      );
    }
    return (
      <DetailSection
        title="Execution plan"
        className="overview-plan-section overview-plan-section-empty"
        meta={
          <span className="task-inline-muted">
            {reportedSteps === null ? "Not reported" : "Empty plan"}
          </span>
        }
      />
    );
  }
  const steps = [...reportedSteps].sort((a, b) => a.index - b.index);
  const done = steps.filter((step) => step.status === "done").length;
  const skipped = steps.filter((step) => step.status === "skipped").length;
  const historical = !live || status !== "dispatched";
  const weighted = steps.every(hasStepEstimate);
  const widthLabel = weighted ? "Segment width follows estimated minutes per step" : "Step estimates incomplete; sized by step count";

  const foldCompleted = steps.length > 5 && done === steps.length;
  const heading = (
    <>
      <span className="overview-plan-head">
        <ChevronRight className="plan-chevron" size={13} aria-hidden="true" />
        <span className="overview-plan-section-counts tabular" aria-label="Reported step counts">
          {historical && "Last reported · "}{formatCount(done)}/{formatCount(steps.length)} completed
          {skipped > 0 ? ` · ${formatCount(skipped)} skipped` : ""}
        </span>
        {foldCompleted && <span className="plan-expand">Expand all</span>}
      </span>
      <span className="plan-meter estimated-plan-meter" role="progressbar" aria-label="Harness-reported step progress"
        aria-valuemin={0} aria-valuemax={steps.length} aria-valuenow={done + skipped}
        aria-valuetext={`Done ${done}, skipped ${skipped}, ${steps.length} steps total. ${widthLabel}`}>
        {steps.map(step => {
          const label = hasStepEstimate(step) ? `Est. ${formatCount(step.estimateMin)}m` : "No estimate recorded";
          return <span key={step.index} data-status={step.status}
            style={{flexGrow: weighted ? step.estimateMin : 1}}
            title={`Step ${step.index} · ${step.title} · ${stepStatusLabel(step.status)} · ${label}`} />;
        })}
      </span>
    </>
  );
  const targets = live && status === "dispatched"
    ? steps.filter(step => step.status === "running" || step.status === "blocked") : [];
  const runningCount = targets.filter(step => step.status === "running").length;
  const statusText = [runningCount && `${runningCount} running`, (targets.length - runningCount) && `${targets.length - runningCount} blocked`].filter(Boolean).join(" · ");
  const long = steps.length > 8;
  function jumpToStep(event: MouseEvent<HTMLButtonElement>, index: number) {
    const button = event.currentTarget;
    const row = button.closest(".overview-plan-section")?.querySelector<HTMLElement>(`[data-step-index="${index}"]`);
    if (!row) return;
    const plan = row.closest<HTMLDetailsElement>(".overview-plan-disclosure");
    if (plan) plan.open = true;
    const picker = button.closest<HTMLDetailsElement>(".plan-step-picker");
    if (picker) picker.open = false;
    row.focus({preventScroll: true});
    row.scrollIntoView({block: "nearest"});
  }
  const list = <PlanStepList steps={steps} historical={historical} foldPrefix={long && status === "dispatched"} />;
  return (
    <DetailSection
      title="Execution plan"
      className="overview-plan-section"
      dataHistorical={historical}
      meta={
        statusText && !long ? <span>{statusText}</span> : undefined
      }
      actions={long && targets.length > 0 ? (
        targets.length === 1 ? (
          <button type="button" className="task-section-link current-step-jump" onClick={event => jumpToStep(event, targets[0].index)}>
            {statusText}
          </button>
        ) : (
          <details className="plan-step-picker">
            <summary>{statusText}</summary>
            {targets.map(step => <button key={step.index} type="button" onClick={event => jumpToStep(event, step.index)}>
              <span>Step {step.index} · {stepStatusLabel(step.status)}</span><strong>{step.title}</strong>
            </button>)}
          </details>
        )
      ) : undefined}
    >
      {waiting && <p className="overview-plan-empty">{waiting}</p>}
      <details key={status} className="overview-plan-disclosure" open={!foldCompleted}>
        <summary className="overview-plan-toggle" title="Expand or collapse step details">
          {heading}<span className="visually-hidden">Step details</span>
        </summary>
        {list}
      </details>
    </DetailSection>
  );
}
