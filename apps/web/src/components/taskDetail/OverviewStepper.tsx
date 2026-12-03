/**
 * Overview mini stepper: one node per Harness Progress step (hollow pending,
 * pulsing running, amber blocked, check done), the active step, and the
 * Harness-reported duration when the step carries both actual timestamps.
 *
 * Plain facts only: an unreported Progress and an accepted empty plan each say
 * so in one sentence, and no duration is inferred from anything but the
 * Harness's own start/end stamps.
 */

import { AlertTriangle, Check } from "lucide-react";

import type { ProgressSummary, StepStatus, TaskRecord } from "../../api/types";
import { formatCount, formatDuration, formatStaleEstimate } from "../../format";

function StepGlyph({ status }: { readonly status: StepStatus }) {
  switch (status) {
    case "done":
    case "skipped":
      return <Check size={12} strokeWidth={2.25} />;
    case "blocked":
      return <AlertTriangle size={12} strokeWidth={1.75} />;
    case "running":
      return <span className="overview-stepper-pulse" />;
    case "pending":
      return null;
  }
}

export function MiniStepper({
  task,
  progressSummary,
  workerOnline,
}: {
  readonly task: TaskRecord;
  readonly progressSummary: ProgressSummary | null;
  readonly workerOnline: boolean;
}) {
  const steps = task.progress;
  const counts =
    progressSummary === null
      ? null
      : `${formatCount(progressSummary.resolvedSteps)}/${formatCount(progressSummary.totalSteps)}` +
        (progressSummary.percentage === null ? "" : ` · ${progressSummary.percentage}%`);
  const estimate =
    progressSummary === null || task.status === "finished" || task.status === "cancelled"
      ? null
      : formatStaleEstimate(
          progressSummary.estimatedRemainingMs,
          task.updatedAtMs,
          workerOnline,
        );

  if (steps === null) {
    return (
      <section className="overview-stepper" data-empty="true" aria-label="Latest Harness progress">
        <p className="overview-stepper-empty">No Harness Progress reported yet.</p>
      </section>
    );
  }
  if (steps.length === 0) {
    return (
      <section className="overview-stepper" data-empty="true" aria-label="Latest Harness progress">
        <p className="overview-stepper-empty">The Harness reported an empty plan.</p>
      </section>
    );
  }

  const active =
    steps.find((step) => step.status === "running") ??
    steps.find((step) => step.status === "blocked") ??
    [...steps].reverse().find((step) => step.status === "done" || step.status === "skipped") ??
    steps[0];
  // Only the Harness's own actual start/end stamps produce a duration.
  const duration =
    active.startedAtMs != null && active.endedAtMs != null
      ? formatDuration(active.startedAtMs, active.endedAtMs)
      : null;

  return (
    <section className="overview-stepper" aria-label="Latest Harness progress">
      <div className="overview-stepper-head">
        <span className="overview-stepper-kicker">Harness Progress</span>
        <span className="header-spacer" />
        {counts === null ? null : (
          <span className="overview-stepper-counts tabular" title="Resolved steps and percentage">
            {counts}
          </span>
        )}
        {estimate === null ? null : (
          <span
            className="overview-stepper-estimate"
            data-stale={estimate.stale ? "true" : undefined}
          >
            {estimate.text}
          </span>
        )}
      </div>
      <ol className="overview-stepper-track">
        {steps.map((step) => (
          <li
            key={step.index}
            className="overview-stepper-node"
            data-status={step.status}
            title={`${step.title} — ${step.status}`}
          >
            <span className="overview-stepper-dot" aria-hidden="true">
              <StepGlyph status={step.status} />
            </span>
            <span className="overview-stepper-label tabular">{step.index}</span>
          </li>
        ))}
      </ol>
      <p className="overview-stepper-active">
        <span className="overview-stepper-index tabular">Step {active.index}</span>
        <span className="overview-stepper-active-title">{active.title}</span>
        {duration === null ? null : (
          <span
            className="overview-stepper-duration tabular"
            title="Harness-reported step duration"
          >
            {duration}
          </span>
        )}
      </p>
    </section>
  );
}
