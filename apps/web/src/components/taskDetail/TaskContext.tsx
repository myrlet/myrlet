import { WorkerMark } from "../workers/WorkerMark";
import { ModelGlyph } from "../workers/ModelGlyph";
import { useMemo, useState, type ReactNode } from "react";
import { formatRepeatInterval, formatRelativeTime, formatTimestamp, slotLabel } from "../../format";
import { CalendarClock, ChevronDown, ChevronRight, Copy, Monitor, Timer, Clock3 } from "lucide-react";
import type { TaskRecord } from "../../api/types";
import { TaskStatusBadge } from "../StatusBadge";
import { holdsClaim, isLiveStatus } from "../../model/taskState";
import { useTaskPresentation } from "../../state/TaskCardFacts";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { RunTelemetry } from "./RunTelemetry";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { TaskRelatedResources } from "./TaskRelatedResources";
import { isRelated, taskDeliverables } from "../../model/taskDeliverables";
import { Relations } from "./OverviewRelations";
import { BlockerDiagnostic, CapabilityDiagnostic, CancellationDiagnostic } from "./TaskDiagnostics";

export function TaskContext({
  task,
  hub,
  onCopyText,
  onSelect,
  onOpenPlan,
  blockersInReader,
  queueInReader,
  cancellationInReader,
  initiallyExpanded = false,
  compact,
  children,
  onInspectWorkers,
}: {
  task: TaskRecord;
  hub: WorkspaceHub;
  onCopyText: (label: string, text: string) => void;
  onSelect: (id: string) => void;
  onOpenPlan?: () => void;
  blockersInReader: boolean;
  queueInReader: boolean;
  cancellationInReader: boolean;
  initiallyExpanded?: boolean;
  compact: boolean;
  children: ReactNode;
  onInspectWorkers: () => void;
}) {
  const related = useMemo(() => taskDeliverables(task).filter(isRelated), [task]);
  const m = useTaskPresentation(task);
  const connected = hub.connection === "connected";
  const executor = task.run?.executorKind ?? m.executorKind;
  const preferredHarness = executor && !task.executorKind && !task.run?.executorKind;
  const assigned = m.worker.kind === "assigned" && m.worker.workerId;
  const showWorker = m.worker.kind !== "none" && !(task.status === "draft" && m.worker.kind === "unclaimed");
  const runModel = task.run?.model?.trim();
  const harness = executor ? `${preferredHarness ? "Preferred harness" : "Harness"} · ${harnessName(executor)}` : undefined;
  const harnessIcon = executor && (
    <span className="context-harness" role="img" title={harness} aria-label={harness}>
      <HarnessGlyph kind={executor} />
    </span>
  );
  const plan = task.status === "running" && connected && task.workerOnline && onOpenPlan ? m.currentPlan : null;
  const live = task.kind === "execution" ? isLiveStatus(task.status) : false;
  // Share the displayed value only at the current precision, never while the
  // wall clock is ticking. Neither measure substitutes for missing telemetry.
  const sameTime = !live && m.activeTime !== "—" && m.activeTime === m.duration;
  const [expanded, setExpanded] = useState(initiallyExpanded);
  const routing = [
    ["Preferred model", task.task.execution?.preferredModel],
    ["Timeout", m.timeout],
    ["Capabilities", m.requiredCapabilities.join(", ")],
  ].filter(([, value]) => value);
  const { repeatEverySeconds, triggerAtMs, repeat } = task.task;
  const slot = holdsClaim(task) ? slotLabel(task.slotId) : null;
  return (
    <aside className="bench-context min-w-0 overflow-y-auto bg-canvas" aria-label="Task context">
      <header>
        <h2>{m.title}</h2>
        <div className="bench-facts">
          <TaskStatusBadge state={m} />
          <span title={`Updated ${formatTimestamp(m.updatedAtMs)}`}><span className="visually-hidden">Updated </span>{m.relativeTime}</span>
          {m.archived && <span>Archived</span>}
          <button
            className="bench-copy context-id mono"
            type="button"
            aria-label="Copy Task ID"
            title={task.id}
            onClick={() => onCopyText("Task ID", task.id)}
          >
            #{task.id.slice(-6)} <Copy size={12} aria-hidden />
          </button>
        </div>
        {!connected && <p role="status">Reconnecting · Last known task data</p>}
        {(showWorker || executor || compact) && (
          <div className="context-identity">
            {assigned ? <WorkerMark id={assigned} label={m.worker.label} /> : showWorker && <Monitor size={16} aria-hidden />}
            <div className="context-agent">
              {showWorker && (
                <div className="context-worker" title={m.worker.title}>
                  <span className="truncate">
                    {m.worker.kind === "preferred" && "Preferred "}{m.worker.label}
                  </span>
                  {slot && <span>{slot}</span>}
                </div>
              )}
              {(executor || runModel) && (
                <div className="context-model">
                  {executor && <span className="context-engine">
                    {harnessIcon}{preferredHarness && "Pref "}{harnessName(executor)}
                  </span>}
                  {runModel && <span className="context-engine">
                    <ModelGlyph model={runModel} />{runModel}
                  </span>}
                </div>
              )}
            </div>
            {compact && (
              <button type="button" className="bench-copy context-toggle" aria-label="Task details" aria-expanded={expanded}
                onClick={() => setExpanded(value => !value)}>
                Details <ChevronDown size={13} aria-hidden />
              </button>
            )}
          </div>
        )}
        {task.status === "draft" && <div className="draft-timing">
          <CalendarClock size={15} aria-hidden />
          <div>
            {triggerAtMs == null ? "Manual trigger" : <time className="tabular" title="Scheduled trigger in local time">
              {formatTimestamp(triggerAtMs)}
            </time>}
            {repeat && <div className="text-muted">{repeatEverySeconds != null
              ? formatRepeatInterval(repeatEverySeconds) : "Next draft is manual"}</div>}
          </div>
        </div>}
        {plan && plan.knownSteps > 0 && (
          <button type="button" className="context-plan" data-source-round={plan.number} onClick={onOpenPlan}
            title={`Open Round ${plan.number} plan`}
            aria-label={`Open Round ${plan.number} plan${plan.focus ? ` · ${plan.focus}` : ""}`}>
            <span className="context-plan-head tabular">
              <span>Current plan</span>
              <span>{plan.completedSteps}/{plan.knownSteps} steps</span>
              <ChevronRight size={14} aria-hidden />
            </span>
            {plan.focus && <span className="context-plan-title" title={plan.focus}>
              {plan.focus}{plan.additional > 0 && ` +${plan.additional}`}
            </span>}
          </button>
        )}
      </header>
      {(live || m.duration) && (
        <dl className="context-times tabular">
          <div title={sameTime ? "Active time and recorded duration at display precision" : "Measured execution across rounds"}>
            <dt><Timer size={13} aria-hidden /> {sameTime ? "Active time & duration" : "Active time"}</dt>
            <dd>{m.activeTime}</dd>
          </div>
          {!sameTime && (
            <div title={live ? "Time since the claim, including idle time" : "Recorded duration"}>
              <dt><Clock3 size={13} aria-hidden /> {live ? "Elapsed" : "Duration"}</dt>
              <dd>{(live ? m.elapsed : m.duration) ?? "—"}</dd>
            </div>
          )}
        </dl>
      )}
      {children}
      {m.stateFacts && m.status !== "running" && task.workerOnline && m.worker.online !== false && (
        <p className="context-state" role="status" data-state={m.statusTone} title={m.stateFacts.detail}>
          {m.status === "idle" && task.workerOnline && task.controlAvailable && connected
            ? "Waiting for input" : m.stateFacts.detail}
        </p>
      )}
      {task.kind === "execution" && task.claimedWorkerId !== null && (live || task.claimReleasedAtMs === null) && (
        <div className="context-rows">
          <div className="context-row" title="The claim is released only when the Worker proves it is safe">
            <span>Claim</span>
            <span className="tabular">
              {task.claimReleasedAtMs === null ? "Retained" : `Released ${formatRelativeTime(task.claimReleasedAtMs)}`}
            </span>
          </div>
          {live && (
            <div className="context-row">
              <span>Live control</span>
              <span>{connected && task.workerOnline && task.controlAvailable ? "Available" : "Unconfirmed"}</span>
            </div>
          )}
        </div>
      )}
      {m.status === "queued" && !queueInReader && (
        <CapabilityDiagnostic
          required={m.requiredCapabilities}
          workers={hub.workers}
          onInspect={onInspectWorkers}
        />
      )}
      {!blockersInReader && m.status === "held" && (
        <BlockerDiagnostic
          task={task}
          snapshots={hub.tasks}
          tree={hub.selectedTree}
          onSelect={onSelect}
          connected={connected}
        />
      )}
      {m.status === "cancelled" && !cancellationInReader && <CancellationDiagnostic task={task} />}
      {live && (task.workerOnline === false || m.worker.online === false) && (
        <p>Worker offline · Last observed {m.statusLabel.toLowerCase()}; this does not prove the execution stopped.</p>
      )}
      <TaskRelatedResources related={related} />
      <Relations
        task={task}
        blockersShown={task.status === "held"}
        tree={hub.selectedTree}
        snapshotTasks={hub.selectedTree?.childSummaries ? [...hub.tasks, ...hub.selectedTree.childSummaries] : hub.tasks}
        snapshotTruncated={hub.snapshot?.tasksTruncated}
        onSelectTask={onSelect}
      />
      <RunTelemetry task={task} onCopyText={onCopyText} />
      {!!routing.length && (
        <section className="context-section" aria-label="Routing">
          <h3>Routing</h3>
          <dl className="context-values">
            {routing.map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd>{value}</dd>
              </div>
            ))}
          </dl>
        </section>
      )}
    </aside>
  );
}
