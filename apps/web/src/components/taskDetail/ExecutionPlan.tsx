/** Task lifecycle controls disclosure. Each checklist row reflects its Harness report. */

import type { MouseEvent } from "react";
import { AlertTriangle, Check, ChevronRight, Circle, LoaderCircle, Minus } from "lucide-react";

import type { ProgressStep, StepStatus, TaskStatus, ProgressSummary } from "../../api/types";
import { formatCount, formatDuration } from "../../format";
import { hasStepEstimate, reportedStepDurationMs } from "./planSegments";


function stepStatusLabel(status: StepStatus): string {
  switch (status) {
    case "pending":
      return "等待执行";
    case "running":
      return "执行中";
    case "blocked":
      return "受阻";
    case "done":
      return "已完成";
    case "skipped":
      return "已跳过";
  }
}

function StepMark({ status }: { readonly status: StepStatus }) {
  switch (status) {
    case "done":
      return <Check size={12} strokeWidth={2.25} aria-hidden="true" />;
    case "skipped":
      return <Minus size={12} strokeWidth={2.25} aria-hidden="true" />;
    case "blocked":
      return <AlertTriangle size={12} strokeWidth={1.75} aria-hidden="true" />;
    case "running":
      return <LoaderCircle className="overview-plan-running" size={13} strokeWidth={2.25} aria-hidden="true" />;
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

function StepCells({ step }: { readonly step: ProgressStep }) {
  const hasEstimate = hasStepEstimate(step);
  return (
    <>
      <span className="overview-plan-mark" aria-hidden="true" title={stepStatusLabel(step.status)}>
        <StepMark status={step.status} />
      </span>
      <span className="overview-plan-title">
        {step.title}
      </span>
      <span
        className="overview-plan-duration tabular"
        aria-hidden={!hasEstimate || undefined}
      >
        {hasEstimate && `预计 ${formatCount(step.estimateMin)}m`}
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
  const cells = <StepCells step={step} />;
  return <li className="overview-plan-step" tabIndex={-1} data-step-index={step.index} data-status={status} data-current={active || undefined}
    aria-label={`步骤 ${step.index}，${step.title}，${historical ? "上次上报为 " : ""}${stepStatusLabel(status)}`}>
    {note || duration !== null ? <details className="overview-plan-item" open={active}>
      <summary className="overview-plan-row">
        {cells}<ChevronRight className="overview-plan-chevron" size={12} aria-hidden="true" />
        <span className="visually-hidden">步骤说明</span>
      </summary>
      <div className="overview-plan-detail">
        {note && <p>{note}</p>}
        {duration !== null && <span className="tabular">实际用时 {duration}</span>}
      </div>
    </details> : <div className="overview-plan-row">{cells}</div>}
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
        <span>已完成 {cut - skipped} 步{skipped > 0 && ` · 跳过 ${skipped} 步`}</span>
        {total !== null && <span className="tabular">预计合计 {formatCount(total)}m</span>}
        <ChevronRight className="prefix-chevron" size={12} aria-hidden="true" />
      </summary>
      <ol className="overview-plan" aria-label="已处理步骤">{prefix.map(row)}</ol>
    </details>}
    <ol className="overview-plan" aria-label="Harness reported steps">{steps.slice(cut).map(row)}</ol>
  </>;
}

export function PlanSection({
  steps: reportedSteps,
  status,
  summary,
  live = true,
}: {
  readonly steps: readonly ProgressStep[] | null;
  readonly status: TaskStatus;
  readonly summary?: ProgressSummary | null;
  readonly live?: boolean;
}) {
  const waiting = status === "queued" ? "等待 Worker 认领" : status === "held" ? "等待前置任务" : null;
  if (!reportedSteps?.length) {
    const aggregate = reportedSteps === null && summary && summary.totalSteps > 0 ? summary : null;
    return (
      <section className="overview-plan-section" aria-label="执行计划">
        <h3>执行计划</h3>
        {waiting && <p className="overview-plan-empty">{waiting}</p>}
        {aggregate ? <>
          <span className="overview-plan-section-counts">已完成或跳过 {aggregate.resolvedSteps}/{aggregate.totalSteps} · 尚无逐步明细</span>
          <progress className="inspector-plan-meter" aria-label="Harness 上报的步骤处理进度" max={aggregate.totalSteps} value={aggregate.resolvedSteps} />
        </> : (!waiting || reportedSteps !== null) && <p className="overview-plan-empty">{reportedSteps === null ? "Harness 尚未报告执行计划。" : "Harness 报告了空计划。"}</p>}
      </section>
    );
  }
  const steps = [...reportedSteps].sort((a, b) => a.index - b.index);
  const done = steps.filter((step) => step.status === "done").length;
  const skipped = steps.filter((step) => step.status === "skipped").length;
  const historical = (!live || status !== "dispatched") && steps.some(step => step.status === "running" || step.status === "blocked");
  const weighted = steps.every(hasStepEstimate);
  const widthLabel = weighted ? "段宽按步骤预计分钟数分配" : "步骤估时不完整，按步骤数显示";

  const heading = (
    <>
      <span className="overview-plan-head">
        <span className="overview-plan-section-counts tabular" aria-label="Reported step counts">
          已完成 {formatCount(done)}/{formatCount(steps.length)} · 跳过 {formatCount(skipped)}
        </span>
        <ChevronRight className="plan-chevron" size={14} aria-hidden="true" />
      </span>
      <span className="inspector-plan-meter estimated-plan-meter" role="progressbar" aria-label="Harness 上报的步骤处理进度"
        aria-valuemin={0} aria-valuemax={steps.length} aria-valuenow={done + skipped}
        aria-valuetext={`已完成 ${done}，跳过 ${skipped}，共 ${steps.length} 步。${widthLabel}`}>
        {steps.map(step => {
          const label = hasStepEstimate(step) ? `预计耗时 ${formatCount(step.estimateMin)}m` : "未记录预计耗时";
          return <span key={step.index} data-status={step.status}
            style={{flexGrow: weighted ? step.estimateMin : 1}}
            title={`第 ${step.index} 步 · ${step.title} · ${stepStatusLabel(step.status)} · ${label}`} />;
        })}
      </span>
      {!weighted && <span className="plan-estimate-note">{widthLabel}</span>}
    </>
  );
  const targets = live && status === "dispatched"
    ? steps.filter(step => step.status === "running" || step.status === "blocked") : [];
  const runningCount = targets.filter(step => step.status === "running").length;
  const statusText = [runningCount && `${runningCount} 执行中`, (targets.length - runningCount) && `${targets.length - runningCount} 受阻`].filter(Boolean).join(" · ");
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
    <section className="overview-plan-section" data-historical={historical || undefined} aria-label="执行计划">
      {waiting && <p className="overview-plan-empty">{waiting}</p>}
      <div className="plan-scan-head">
        <h3>执行计划</h3>
        {statusText && !long && <span>{statusText}</span>}
        {long && targets.length === 1 && (
          <button type="button" className="task-section-link current-step-jump" onClick={event => jumpToStep(event, targets[0].index)}>
            {statusText}
          </button>
        )}
        {long && targets.length > 1 && (
          <details className="plan-step-picker">
            <summary>{statusText}</summary>
            {targets.map(step => <button key={step.index} type="button" onClick={event => jumpToStep(event, step.index)}>
              <span>第 {step.index} 步 · {stepStatusLabel(step.status)}</span><strong>{step.title}</strong>
            </button>)}
          </details>
        )}
      </div>
      <details key={status} className="overview-plan-disclosure" open={status === "dispatched"}>
        <summary className="overview-plan-toggle" title="展开或收起步骤明细">
          {heading}<span className="visually-hidden">步骤明细</span>
        </summary>
        {list}
      </details>
    </section>
  );
}
