/**
 * Overview: where the Task currently stands, in the order an operator reads it.
 *
 * 1. the Harness Progress as a horizontal mini stepper (`OverviewStepper`),
 * 2. the blocking callout when the Task is held or has unfinished blockers,
 * 3. the Harness Summary (`OverviewSections`, only without a Result),
 * 4. a 2×2 Worker / Category / Owner / Updated grid,
 * 5. inline relations (`OverviewRelations`),
 * 6. the Prompt (`OverviewSections`, clamped to two lines).
 *
 * A latest Result still leads a finished Task and appears in the supporting
 * area otherwise. Nothing here predicts remaining time or infers a step time
 * the Harness did not report.
 */

import type { Ref } from "react";
import { AlertTriangle, Bot, Clock3, Crown, Tag } from "lucide-react";

import type {
  BlockingDependency,
  ProgressSummary,
  TaskRecord,
  TaskStatus,
  TaskTreeResponse,
} from "../../api/types";
import { shortId } from "../../model/shortId";
import { ResultPreview } from "../ResultPreview";
import { TaskStatusBadge } from "../StatusBadge";
import { IdValue, MetaCell, TimestampValue } from "./fields";
import { MiniStepper } from "./OverviewStepper";
import { HarnessSummary, PromptSection } from "./OverviewSections";
import { Relations } from "./OverviewRelations";

export interface OverviewViewProps {
  readonly task: TaskRecord;
  /** Derived Progress counts from the Snapshot task summary. */
  readonly progressSummary: ProgressSummary | null;
  /** Bounded tree read, so relations resolve real titles and statuses. */
  readonly tree: TaskTreeResponse | null;
  readonly onCopyText: (label: string, text: string) => void;
  /** Opens the full-result reader. */
  readonly onOpenReader: () => void;
  /** The `Read full result` trigger; focus returns here after closing. */
  readonly readerTriggerRef?: Ref<HTMLButtonElement>;
  /** Opens a related Task; used by blockers and relations. */
  readonly onSelectTask?: (taskId: string) => void;
  /** Display labels keyed by Worker id, so the Overview states a name. */
  readonly workerLabels?: ReadonlyMap<string, string>;
  /** Opens the Workers surface focused on that Worker. */
  readonly onOpenWorker?: (workerId: string) => void;
}

/** Order unresolved prerequisites by the state that is closer to running. */
const BLOCKING_STATUS_ORDER: Readonly<Record<TaskStatus, number>> = {
  dispatched: 0,
  queued: 1,
  held: 2,
  finished: 3,
  cancelled: 4,
};

function sortedBlocking(blockedBy: readonly BlockingDependency[]): BlockingDependency[] {
  return [...blockedBy].sort(
    (left, right) =>
      BLOCKING_STATUS_ORDER[left.status] - BLOCKING_STATUS_ORDER[right.status] ||
      left.taskId.localeCompare(right.taskId),
  );
}

/**
 * A claimed Worker as its display name, opening the Workers surface for that
 * Worker. The raw id stays in the tooltip so it is never lost.
 */
function WorkerValue({
  workerId,
  label,
  onOpenWorker,
}: {
  readonly workerId: string | null;
  readonly label: string | null;
  readonly onOpenWorker?: (workerId: string) => void;
}) {
  if (workerId === null || workerId === "") {
    return <span className="detail-value cell-empty">— (unclaimed)</span>;
  }
  const text = label ?? workerId;
  if (onOpenWorker === undefined) {
    return (
      <span className="detail-value mono" title={workerId}>
        {text}
      </span>
    );
  }
  return (
    <button
      type="button"
      className="detail-worker-link"
      title={`${workerId} — open Workers`}
      onClick={() => onOpenWorker(workerId)}
    >
      {text}
    </button>
  );
}


/* --------------------------------------------------------------------- */
/* 2. Blocking callout                                                    */
/* --------------------------------------------------------------------- */

function BlockedCallout({
  task,
  onSelectTask,
}: {
  readonly task: TaskRecord;
  readonly onSelectTask?: (taskId: string) => void;
}) {
  if (task.status !== "held" && task.blockedBy.length === 0) {
    return null;
  }
  if (task.blockedBy.length === 0) {
    return (
      <section className="overview-blocked" aria-label="Blocking dependencies">
        <div className="overview-blocked-head">
          <AlertTriangle size={13} strokeWidth={1.75} aria-hidden="true" />
          <span>No blocking dependency is recorded for this Held Task.</span>
        </div>
      </section>
    );
  }

  const ordered = sortedBlocking(task.blockedBy);
  return (
    <section className="overview-blocked" aria-label="Blocking dependencies">
      <div className="overview-blocked-head">
        <AlertTriangle size={13} strokeWidth={1.75} aria-hidden="true" />
        <span>
          {ordered.length === 1
            ? "1 prerequisite unfinished"
            : `${ordered.length} prerequisites unfinished`}
        </span>
      </div>
      <ul className="dep-list">
        {ordered.map((dependency) => (
          <li key={dependency.taskId}>
            <div className="dep-card">
              <button
                type="button"
                className="dep-card-main"
                onClick={() => onSelectTask?.(dependency.taskId)}
                disabled={onSelectTask === undefined}
                aria-label={`Open blocking Task ${dependency.taskId}`}
                title={dependency.taskId}
              >
                <span className="dep-card-title mono">{shortId(dependency.taskId)}</span>
              </button>
              <TaskStatusBadge status={dependency.status} compact />
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

/* --------------------------------------------------------------------- */
/* Overview                                                               */
/* --------------------------------------------------------------------- */

export function OverviewView({
  task,
  progressSummary,
  tree,
  onCopyText,
  onOpenReader,
  readerTriggerRef,
  onSelectTask,
  workerLabels,
  onOpenWorker,
}: OverviewViewProps) {
  const definition = task.task;
  const hasResult = task.resultMarkdown !== null;
  const resultLeads = task.status === "finished" && hasResult;
  const showsEmptyResult = task.status === "finished" && !hasResult;
  const showSummary = !hasResult && task.harnessSummary !== null;

  const resultPreview = hasResult ? (
    <ResultPreview
      markdown={task.resultMarkdown ?? ""}
      recordedAtMs={task.resultRecordedAtMs}
      onCopyText={onCopyText}
      onOpenReader={onOpenReader}
      triggerRef={readerTriggerRef}
    />
  ) : null;

  return (
    <>
      {resultLeads ? resultPreview : null}

      <MiniStepper task={task} progressSummary={progressSummary} />

      <BlockedCallout task={task} onSelectTask={onSelectTask} />

      {showSummary ? (
        <HarnessSummary
          key={`summary:${task.id}`}
          summary={task.harnessSummary ?? ""}
          onCopyText={onCopyText}
        />
      ) : null}

      <div className="meta-grid-2x2">
        <MetaCell label="Worker" icon={<Bot size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <WorkerValue
            workerId={task.claimedWorkerId}
            label={
              task.claimedWorkerId === null
                ? null
                : workerLabels?.get(task.claimedWorkerId) ?? null
            }
            onOpenWorker={onOpenWorker}
          />
        </MetaCell>
        <MetaCell label="Category" icon={<Tag size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <span className={definition.category === "" ? "cell-empty" : undefined}>
            {definition.category === "" ? "—" : definition.category}
          </span>
        </MetaCell>
        <MetaCell label="Owner" icon={<Crown size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <IdValue id={task.ownerWorkerId} empty="— (no owner)" />
        </MetaCell>
        <MetaCell label="Updated" icon={<Clock3 size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <TimestampValue ms={task.updatedAtMs} />
        </MetaCell>
      </div>

      {resultLeads ? null : resultPreview}

      {showsEmptyResult ? (
        <section className="detail-section" aria-label="Task result">
          <h3 className="detail-section-title">Result</h3>
          <p className="detail-empty">No Result was written for this Task.</p>
        </section>
      ) : null}

      <Relations task={task} tree={tree} onSelectTask={onSelectTask} />

      <PromptSection key={`prompt:${task.id}`} prompt={definition.prompt} onCopyText={onCopyText} />
    </>
  );
}
