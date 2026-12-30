import { taskTiming } from "../../model/activityTiming";
import { ProgressMeter } from "../CardReport";
import { ProgressTrail } from "./ProgressTrail";
import { useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { formatDurationMs, slotLabel } from "../../format";
import { pressure } from "../../model/dispatch";
import type { RoundSummary, TaskRecord } from "../../api/types";
import { holdsClaim, isLiveStatus } from "../../model/taskState";
import { useTaskPresentation } from "../../state/TaskCardFacts";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { TaskRelatedResources } from "./TaskRelatedResources";
import { isRelated, taskDeliverables } from "../../model/taskDeliverables";
import { Relations } from "./OverviewRelations";
import { BlockerDiagnostic, CapabilityDiagnostic, CancellationDiagnostic } from "./TaskDiagnostics";
import { ContextBottom } from "./context/ContextBottom";
import { ContextIdentity } from "./context/ContextIdentity";
import {
  executionChips,
  roleTagOf,
  sessionIdOf,
  timeBreakdown,
  tokenUsageSummary,
} from "./context/contextFacts";

export function TaskContext({
  task,
  hub,
  onCopyText,
  onSelect,
  onOpenPlan,
  onSelectRound,
  overviewRounds,
  selectedRound = null,
  hasMoreRounds = false,
  loadingMoreRounds = false,
  onLoadMoreRounds,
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
  onSelectRound?: (roundNumber: number) => void;
  overviewRounds?: readonly RoundSummary[];
  selectedRound?: number | null;
  hasMoreRounds?: boolean;
  loadingMoreRounds?: boolean;
  onLoadMoreRounds?: () => void;
  blockersInReader: boolean;
  queueInReader: boolean;
  cancellationInReader: boolean;
  initiallyExpanded?: boolean;
  compact: boolean;
  children?: ReactNode;
  onInspectWorkers: () => void;
}) {
  const related = useMemo(() => taskDeliverables(task).filter(isRelated), [task]);
  const m = useTaskPresentation(task);
  const connected = hub.connection === "connected";
  const executor = task.run?.executorKind ?? m.executorKind;
  const preferredHarness = Boolean(executor && !task.executorKind && !task.run?.executorKind);
  const runModel = task.run?.model?.trim();
  const plan = m.lastRound ?? (connected && task.workerOnline ? m.currentPlan : null);
  const loadedRounds = overviewRounds?.length ?? 0;
  const roundList = useRef<HTMLOListElement>(null);
  const pendingFocus = useRef<number | null>(null);
  useLayoutEffect(() => {
    const index = pendingFocus.current;
    if (index === null || loadingMoreRounds) return;
    pendingFocus.current = null;
    if (loadedRounds <= index) return;
    const firstNew = roundList.current?.children[index]?.querySelector("button");
    firstNew?.focus({ preventScroll: true });
    firstNew?.scrollIntoView?.({ block: "nearest" });
  }, [loadedRounds, loadingMoreRounds]);
  const partialRounds = loadedRounds > 0 && loadedRounds < task.rounds.observed;
  const roundCount = partialRounds
    ? `${loadedRounds} of ${task.rounds.observed} rounds loaded`
    : `${task.rounds.observed} rounds`;
  const timing = overviewRounds && taskTiming(task, overviewRounds, m.nowMs);
  const live = isLiveStatus(task.status);
  // Share the displayed value only at the current precision, never while the
  // wall clock is ticking. Neither measure substitutes for missing telemetry.
  const active = m.activeTime !== "—" ? m.activeTime : null;
  const duration = live ? m.elapsed : m.duration;
  const sameTime = !live && active === duration;
  const timeSplit = useMemo(
    () => timeBreakdown(task.rounds.activeMs, timing),
    [task.rounds.activeMs, timing?.queue, timing?.tools, timing?.wait],
  );
  const highContextPressure = task.rounds.observed >= 6 || pressure(overviewRounds);
  const online = task.workerOnline && m.worker.online !== false;
  const [expanded, setExpanded] = useState(initiallyExpanded);
  const slot = holdsClaim(task) ? slotLabel(task.slotId) : null;
  const roleTag = roleTagOf(task.task.tags);
  const handle = task.task.handle ?? null;
  const sessionId = sessionIdOf(task.run);
  const usage = task.rounds.usage;
  const usageSummary = tokenUsageSummary(usage);
  const showTimesCard = Boolean((live || m.duration) && (active || duration));
  const showUsageCard = !!usageSummary.summary && !!usage;
  const chips = executionChips({
    endOutcome: task.run?.endOutcome,
    toolsMs: timing?.tools,
    hasTimeBreakdown: timeSplit !== null,
    timeout: m.timeout,
    preferredModel: task.task.execution?.preferredModel,
    requiredCapabilities: m.requiredCapabilities,
  });
  const snapshotTasks = hub.selectedTree?.childSummaries
    ? [...hub.tasks, ...hub.selectedTree.childSummaries]
    : hub.tasks;
  return (
    <aside className="bench-context bg-canvas" aria-label="Task context">
      <div className="context-top">
      <header>
        <ContextIdentity
          task={task}
          presentation={m}
          connected={connected}
          online={online}
          live={live}
          compact={compact}
          expanded={expanded}
          onToggleExpanded={() => setExpanded(value => !value)}
          executor={executor}
          preferredHarness={preferredHarness}
          runModel={runModel}
          slot={slot}
          roleTag={roleTag}
          handle={handle}
          sessionId={sessionId}
          onCopyText={onCopyText}
          onSelect={onSelect}
        />
        {onOpenPlan && plan && plan.knownSteps > 0 && (
          <ProgressTrail key={plan.number} plan={plan} overview={!!overviewRounds} onOpen={onOpenPlan} />
        )}
        {overviewRounds && !plan?.knownSteps && task.rounds.knownSteps > 0 && (
          <div className="context-plan context-plan-total">
            <span className="context-plan-head tabular">
              <span>{task.rounds.observed > 1 ? roundCount : "Plan"}</span>
              <span>{task.rounds.completedSteps}/{task.rounds.knownSteps} steps</span>
            </span>
            <ProgressMeter completed={task.rounds.completedSteps} known={task.rounds.knownSteps} label="Reported steps across rounds" />
          </div>
        )}
        {task.rounds.observed > 1 && overviewRounds && overviewRounds.length > 0 && (
          <div className="context-rounds">
            {plan?.knownSteps || (partialRounds && !task.rounds.knownSteps) ? (
              <span className="context-plan-head tabular">
                <span>{roundCount}</span>
                {task.rounds.knownSteps > 0 && <span>{task.rounds.completedSteps}/{task.rounds.knownSteps} steps</span>}
              </span>
            ) : null}
            <ol ref={roundList} className="context-round-list" aria-label="Round history">
              {overviewRounds.map(round => {
                const dur = round.endedAtMs == null ? "Running" : formatDurationMs(round.endedAtMs - round.startedAtMs) ?? "—";
                const steps = round.knownSteps > 0 ? `${round.completedSteps}/${round.knownSteps}` : null;
                return (
                  <li key={round.number}>
                    <button
                      type="button"
                      className="context-round-row tabular"
                      aria-current={selectedRound === round.number ? "true" : undefined}
                      data-selected={selectedRound === round.number || undefined}
                      data-open={round.endedAtMs === null || undefined}
                      onClick={() => onSelectRound?.(round.number)}
                    >
                      <span className="context-round-dot" aria-hidden />
                      <span className="context-round-name">Round {round.number}</span>
                      {steps && <span className="context-round-steps">{steps}</span>}
                      <span className="context-round-dur">{dur}</span>
                    </button>
                  </li>
                );
              })}
              {hasMoreRounds && onLoadMoreRounds && <li>
                {/* Native disabled would blur the trigger before the next page arrives. */}
                <button type="button" className="context-round-row context-round-more"
                  aria-disabled={loadingMoreRounds}
                  onBlur={() => { pendingFocus.current = null; }}
                  onClick={event => {
                    if (loadingMoreRounds) return;
                    pendingFocus.current = event.detail === 0 && event.currentTarget === document.activeElement
                      ? loadedRounds : null;
                    onLoadMoreRounds();
                  }}>
                  {loadingMoreRounds ? "Loading more rounds…" : "Load more rounds"}
                </button>
              </li>}
            </ol>
          </div>
        )}
      </header>
      {children}
      {m.stateFacts && online && (m.status === "starting" || m.status === "closing") && (
        <p className="context-state" role="status" data-state={m.statusTone}>{m.stateFacts.detail}</p>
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
      <TaskRelatedResources related={related} />
      <Relations
        task={task}
        blockersShown={task.status === "held"}
        tree={hub.selectedTree}
        snapshotTasks={snapshotTasks}
        snapshotTruncated={hub.snapshot?.tasksTruncated}
        onSelectTask={onSelect}
      />
      </div>
      <ContextBottom
        timing={timeSplit}
        usageSummary={usageSummary}
        highContextPressure={highContextPressure}
        execChips={chips}
        live={live}
        active={active}
        duration={duration}
        sameTime={sameTime}
        showTimesCard={showTimesCard}
        showUsageCard={showUsageCard}
        onCopyTaskId={() => onCopyText("Task ID", task.id)}
        usage={usage}
      />
    </aside>
  );
}
