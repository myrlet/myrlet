/** Task lifecycle controls disclosure. Each checklist row reflects its Harness report. */

import { AlertTriangle, Check, ChevronRight, Circle, LoaderCircle, Minus } from "lucide-react";

import type { ProgressStep, StepStatus, TaskStatus, ProgressSummary } from "../../api/types";
import { formatCount, formatDuration } from "../../format";
import { planSegments, planSegmentWidths, reportedStepDurationMs } from "./planSegments";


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
  const duration = stepDuration(step);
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
        aria-hidden={duration === null ? true : undefined}
      >
        {duration === null ? null : (
          <>
            <span className="visually-hidden">用时 </span>
            {duration}
          </>
        )}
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
  const status = step.status;
  if (note === "") {
    return (
      <li
        className="overview-plan-step"
        data-status={status}
        aria-label={`步骤 ${step.index}，${step.title}，${historical ? "上次上报为 " : ""}${stepStatusLabel(status)}`}
      >
        <div className="overview-plan-row">
          <span className="overview-plan-chevron-spacer" aria-hidden="true" />
          <StepCells step={step} />
        </div>
      </li>
    );
  }
  return (
    <li
      className="overview-plan-step"
      data-status={status}
      aria-label={`步骤 ${step.index}，${step.title}，${historical ? "上次上报为 " : ""}${stepStatusLabel(status)}`}
    >
      <details className="overview-plan-item">
        <summary className="overview-plan-row">
          <ChevronRight className="overview-plan-chevron" size={12} aria-hidden="true" />
          <StepCells step={step} />
          <span className="visually-hidden">步骤说明</span>
        </summary>
        <p className="overview-plan-detail">{note}</p>
      </details>
    </li>
  );
}

function PlanStepList({
  steps,
  historical,
}: {
  readonly steps: readonly ProgressStep[];
  readonly historical: boolean;
}) {
  return (
    <ol className="overview-plan" aria-label="Harness reported steps">
      {steps.map((step) => (
        <StepRow key={step.index} step={step} historical={historical} />
      ))}
    </ol>
  );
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
      <section className="overview-plan-section" aria-label="Execution Plan">
        <h3>Execution Plan</h3>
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
  const historical = !live && steps.some(step => step.status === "running" || step.status === "blocked");
  const segments = planSegments(steps);
  const widths = planSegmentWidths(segments);

  const heading = (
    <>
      <span className="overview-plan-head">
        <span className="plan-title">Execution Plan</span>
        <span className="overview-plan-section-counts tabular" aria-label="Reported step counts">
          已完成 {formatCount(done)}/{formatCount(steps.length)} · 跳过 {formatCount(skipped)}
        </span>
        <ChevronRight className="plan-chevron" size={14} aria-hidden="true" />
      </span>
      <span className="inspector-plan-meter" role="progressbar" aria-label="Harness 上报的步骤处理进度"
        aria-valuemin={0} aria-valuemax={steps.length} aria-valuenow={done + skipped}
        aria-valuetext={`已完成 ${done}，跳过 ${skipped}，共 ${steps.length} 步；分段按上报状态着色，有真实起止时间的步骤按耗时分配宽度，其余等宽`}>
        {segments.map((segment, position) => (
          <span
            key={segment.index}
            data-status={segment.status}
            data-weighted={segment.timed ? "true" : undefined}
            style={{ width: `${widths[position]}%` }}
            title={[
              `步骤 ${segment.index}`,
              steps[position].title,
              stepStatusLabel(segment.status),
              stepDuration(steps[position]) === null
                ? "未记录耗时 · 等宽段"
                : `上报耗时 ${stepDuration(steps[position])}`,
            ].join(" · ")}
          />
        ))}
      </span>
    </>
  );
  const list = <PlanStepList steps={steps} historical={historical} />;
  return (
    <section className="overview-plan-section" data-historical={historical || undefined} aria-label="Execution Plan">
      {waiting && <p className="overview-plan-empty">{waiting}</p>}
      <details key={status} className="overview-plan-disclosure" open={status === "dispatched"}>
        <summary className="overview-plan-toggle" title="展开或收起步骤明细">
          {heading}<span className="visually-hidden">步骤明细</span>
        </summary>
        {list}
      </details>
    </section>
  );
}
