import { PriorityMark } from "../TaskCard";
import { WorkerMark } from "../workers/WorkerMark";
import { ModelGlyph } from "../workers/ModelGlyph";
import { useMemo, useState, type ReactNode } from "react";
import { formatTimestamp, slotLabel } from "../../format";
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
  const active = m.activeTime !== "—" ? m.activeTime : null;
  const duration = live ? m.elapsed : m.duration;
  const sameTime = !live && active === duration;
  const online = task.workerOnline && m.worker.online !== false;
  const controllable = connected && online && task.controlAvailable;
  const [expanded, setExpanded] = useState(initiallyExpanded);
  const routing = [
    ["Preferred model", task.task.execution?.preferredModel],
    ["Timeout", m.timeout],
    ["Capabilities", m.requiredCapabilities.join(", ")],
  ].filter(([, value]) => value);
  const slot = holdsClaim(task) ? slotLabel(task.slotId) : null;
  const roleTag = task.task.tags?.find((tag) => tag.startsWith("role:"))?.slice("role:".length) ?? null;
  const handle = task.task.handle ?? null;
  return (
    <aside className="bench-context min-w-0 overflow-y-auto bg-canvas" aria-label="Task context">
      <header>
        <h2>{m.title}</h2>
        <div className="bench-facts">
          <TaskStatusBadge state={m} />
          <PriorityMark priority={m.priority} />
          {task.task.sourceTaskId && <button type="button" className="bench-copy" onClick={() => onSelect(task.task.sourceTaskId!)} title={task.task.sourceTaskId}>
            Retry of #{task.task.sourceTaskId.slice(-6)}
          </button>}
          {handle && (
            <button
              type="button"
              className="hub-pill hub-pill-accent mono"
              title={`Copy @${handle}`}
              onClick={() => onCopyText("Task handle", `@${handle}`)}
            >
              @{handle}
            </button>
          )}
          {roleTag && (
            <span className="hub-pill mono" title={`Created from Role blueprint · ${roleTag}`}>
              role:{roleTag}
            </span>
          )}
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
            {assigned ? <WorkerMark id={assigned} label={m.worker.label} osFamily={m.worker.osFamily} /> : showWorker && <Monitor size={16} aria-hidden />}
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
          Manual trigger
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
      {(live || m.duration) && (active || duration) && (
        <dl className="context-times tabular">
          {active && <div title={sameTime ? "Active time and recorded duration at display precision" : "Measured execution across rounds"}>
            <dt><Timer size={13} aria-hidden /> {sameTime ? "Active time & duration" : "Active time"}</dt>
            <dd>{active}</dd>
          </div>}
          {!sameTime && duration && (
            <div title={live ? "Time since the claim, including idle time" : "Recorded duration"}>
              <dt><Clock3 size={13} aria-hidden /> {live ? "Elapsed" : "Duration"}</dt>
              <dd>{duration}</dd>
            </div>
          )}
        </dl>
      )}
      {children}
      {m.stateFacts && online && (m.status === "starting" || m.status === "closing") && (
        <p className="context-state" role="status" data-state={m.statusTone}>{m.stateFacts.detail}</p>
      )}
      {m.status === "idle" && controllable && <p className="context-state">Waiting for input</p>}
      {live && online && (
        <div className="context-row">
          <span>Live control</span>
          <span>{controllable ? "Available" : "Unconfirmed"}</span>
        </div>
      )}
      {!live && task.claimedWorkerId && task.claimReleasedAtMs === null && (
        <p className="context-state">Worker still holds this slot</p>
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
        <p>Worker offline · Last seen {m.statusLabel.toLowerCase()}</p>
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
