import { taskTiming } from "../../model/activityTiming";
import { ProgressMeter } from "../CardReport";
import { ProgressTrail } from "./ProgressTrail";
import { PriorityMark } from "../TaskCard";
import { WorkerMark } from "../workers/WorkerMark";
import { ModelGlyph } from "../workers/ModelGlyph";
import { useMemo, useState, type ReactNode } from "react";
import { formatCount, formatDurationMs, formatTimestamp, RUN_END_OUTCOME_LABELS, slotLabel } from "../../format";
import { pressure } from "../../model/dispatch";
import { CalendarClock, ChevronDown, Copy, Monitor, Timer, Clock3 } from "lucide-react";
import type { RoundSummary, TaskRecord } from "../../api/types";
import { TaskStatusBadge } from "../StatusBadge";
import { holdsClaim, isLiveStatus } from "../../model/taskState";
import { tokenCount } from "../../model/triage";
import { useTaskPresentation } from "../../state/TaskCardFacts";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { formatTokens, TokenBar } from "./TokenUsage";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { TaskRelatedResources } from "./TaskRelatedResources";
import { isRelated, taskDeliverables } from "../../model/taskDeliverables";
import { Relations } from "./OverviewRelations";
import { BlockerDiagnostic, CapabilityDiagnostic, CancellationDiagnostic } from "./TaskDiagnostics";
import { SurfaceCard } from "../../shared/ui/SurfaceCard";
import { Tooltip } from "../../shared/ui/Tooltip";

export function TaskContext({
  task,
  hub,
  onCopyText,
  onSelect,
  onOpenPlan,
  onSelectRound,
  overviewRounds,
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
  const preferredHarness = executor && !task.executorKind && !task.run?.executorKind;
  const assigned = m.worker.kind === "assigned" && m.worker.workerId;
  const showWorker = !(task.status === "draft" && m.worker.kind === "unclaimed");
  const runModel = task.run?.model?.trim();
  const harness = executor ? `${preferredHarness ? "Preferred harness" : "Harness"} · ${harnessName(executor)}` : undefined;
  const harnessIcon = executor && (
    <span className="context-harness" role="img" aria-label={harness}>
      <HarnessGlyph kind={executor} />
    </span>
  );
  const plan = m.lastRound ?? (connected && task.workerOnline ? m.currentPlan : null);
  const timing = overviewRounds && taskTiming(task, overviewRounds, m.nowMs);
  const live = isLiveStatus(task.status);
  // Share the displayed value only at the current precision, never while the
  // wall clock is ticking. Neither measure substitutes for missing telemetry.
  const active = m.activeTime !== "—" ? m.activeTime : null;
  const duration = live ? m.elapsed : m.duration;
  const sameTime = !live && active === duration;
  const timeSplit = useMemo(() => {
    const rawParts: { label: string; ms: number; color: string }[] = [];
    const toolsMs = timing?.tools != null && timing.tools > 0 ? Math.min(timing.tools, task.rounds.activeMs) : 0;
    const execMs = Math.max(0, task.rounds.activeMs - toolsMs);
    if (execMs > 0) {
      rawParts.push({ label: "Model / I/O", ms: execMs, color: "var(--status-running-fg)" });
    }
    if (toolsMs > 0) {
      rawParts.push({ label: "Tools", ms: toolsMs, color: "var(--usage-output)" });
    }
    if (timing?.wait != null && timing.wait > 0) {
      rawParts.push({ label: "Idle", ms: timing.wait, color: "var(--status-idle-fg)" });
    }
    if (timing?.queue != null && timing.queue > 0) {
      rawParts.push({ label: "Before claim", ms: timing.queue, color: "var(--border-strong)" });
    }
    const rawTotal = rawParts.reduce((sum, p) => sum + p.ms, 0);
    const parts = rawParts.filter((p) => p.ms >= 1000 || (rawTotal > 0 && p.ms / rawTotal >= 0.01));
    if (parts.length < 2) return null;
    const totalMs = parts.reduce((sum, p) => sum + p.ms, 0);
    const TICK_COUNT = 28;
    const ticks: string[] = [];
    let assigned = 0;
    parts.forEach((p, idx) => {
      const share = idx === parts.length - 1
        ? Math.max(1, TICK_COUNT - assigned)
        : Math.max(1, Math.round((p.ms / totalMs) * TICK_COUNT));
      const count = Math.min(share, TICK_COUNT - assigned);
      for (let i = 0; i < count; i++) ticks.push(p.color);
      assigned += count;
    });
    return {
      totalMs,
      ticks,
      parts: parts.map((p) => ({ ...p, pct: Math.round((p.ms / totalMs) * 100) })),
    };
  }, [task.rounds.activeMs, timing?.queue, timing?.tools, timing?.wait]);
  const highContextPressure = task.rounds.observed >= 6 || pressure(overviewRounds);
  const online = task.workerOnline && m.worker.online !== false;
  const [expanded, setExpanded] = useState(initiallyExpanded);
  const slot = holdsClaim(task) ? slotLabel(task.slotId) : null;
  const roleTag = task.task.tags?.find((tag) => tag.startsWith("role:"))?.slice("role:".length) ?? null;
  const handle = task.task.handle ?? null;
  const sessionId = task.run?.sessionId?.trim() || null;
  const tokens = tokenCount(task.rounds.usage);
  const usage = task.rounds.usage;
  const hasCache = usage?.cacheReadTokens != null || usage?.cacheWriteTokens != null;
  const totalInput = usage ? (usage.inputTokens ?? 0) + (usage.cacheReadTokens ?? 0) + (usage.cacheWriteTokens ?? 0) : 0;
  const cacheHitPct = usage?.cacheReadTokens != null && totalInput > 0
    ? Math.round((usage.cacheReadTokens / totalInput) * 100)
    : null;
  const usageSummary = tokens === null ? (hasCache ? "Cache only" : null) : `${formatTokens(tokens)} tok`;
  const showTimesCard = (live || m.duration) && (active || duration);
  const showUsageCard = !!usageSummary && !!task.rounds.usage;
  const execChips = [
    task.run?.endOutcome ? { label: "Outcome", value: RUN_END_OUTCOME_LABELS[task.run.endOutcome] } : null,
    !timeSplit && timing?.tools != null && timing.tools > 0 ? { label: "Tool time", value: formatDurationMs(timing.tools)! } : null,
    m.timeout ? { label: "Timeout", value: m.timeout } : null,
    task.task.execution?.preferredModel ? { label: "Pref model", value: task.task.execution.preferredModel, mono: true } : null,
    m.requiredCapabilities.length > 0 ? { label: "Cap", value: m.requiredCapabilities.join(", "), mono: true } : null,
  ].filter((x): x is { label: string; value: string; mono?: boolean } => x !== null);
  return (
    <aside className="bench-context bg-canvas" aria-label="Task context">
      <div className="context-top">
      <header>
        <h2 title={m.title}>{m.title}</h2>
        <div className="bench-facts">
          <TaskStatusBadge state={m.status} />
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
        {live && connected && !online && <p className="context-stale">Worker offline · Last seen {m.statusLabel.toLowerCase()}</p>}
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
                <div
                  className="context-model"
                  role="group"
                  aria-label={[
                    executor && `${preferredHarness ? "Preferred " : ""}${harnessName(executor)} harness`,
                    runModel && `Model ${runModel}`,
                  ].filter(Boolean).join(" · ")}
                >
                  {executor && harness && (
                    <Tooltip label={harness}>
                      <button type="button" className="context-engine" aria-label={harness}>
                        {harnessIcon}
                      </button>
                    </Tooltip>
                  )}
                  {runModel && (
                    <Tooltip label={`Model · ${runModel}`}>
                      <button type="button" className="context-engine" aria-label={`Model · ${runModel}`}>
                        <ModelGlyph model={runModel} showTitle={false} />
                      </button>
                    </Tooltip>
                  )}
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
        {sessionId && (
          <div className="context-session-row">
            <span className="context-session-label">Session</span>
            <button
              type="button"
              className="bench-copy context-session-copy mono"
              aria-label="Copy harness session ID"
              title={sessionId}
              onClick={() => onCopyText("Harness session ID", sessionId)}
            >
              <span className="truncate">{sessionId}</span>
              <Copy size={11} aria-hidden />
            </button>
          </div>
        )}
        {task.status === "draft" && (
          <div className="draft-timing flex flex-wrap items-center justify-between gap-2">
            <span className="inline-flex items-center gap-1.5">
              <CalendarClock size={15} aria-hidden />
              Manual trigger
            </span>
            <button
              type="button"
              className="bench-copy mono"
              title={`myrlet update task:${task.id} --status queued`}
              onClick={() => onCopyText("Enqueue command", `myrlet update task:${task.id} --status queued`)}
            >
              <Copy size={11} aria-hidden /> Copy CLI
            </button>
          </div>
        )}
        {onOpenPlan && plan && plan.knownSteps > 0 && (
          <ProgressTrail key={plan.number} plan={plan} overview={!!overviewRounds} onOpen={onOpenPlan} />
        )}
        {overviewRounds && !plan?.knownSteps && task.rounds.knownSteps > 0 && (
          <div className="context-plan context-plan-total">
            <span className="context-plan-head tabular">
              <span>{task.rounds.observed > 1 ? `${task.rounds.observed} rounds` : "Plan"}</span>
              <span>{task.rounds.completedSteps}/{task.rounds.knownSteps} steps</span>
            </span>
            <ProgressMeter completed={task.rounds.completedSteps} known={task.rounds.knownSteps} label="Reported steps across rounds" />
          </div>
        )}
        {task.rounds.observed > 1 && overviewRounds && overviewRounds.length > 0 && (
          <div className="context-rounds" aria-label="Rounds">
            {plan?.knownSteps ? (
              <span className="context-plan-head tabular">
                <span>{task.rounds.observed} rounds</span>
                {task.rounds.knownSteps > 0 && <span>{task.rounds.completedSteps}/{task.rounds.knownSteps} steps</span>}
              </span>
            ) : null}
            <ul className="context-round-list">
              {[...overviewRounds].reverse().map(round => {
                const dur = round.endedAtMs == null ? "Running" : formatDurationMs(round.endedAtMs - round.startedAtMs) ?? "—";
                const steps = round.knownSteps > 0 ? `${round.completedSteps}/${round.knownSteps}` : null;
                return (
                  <li key={round.number}>
                    <button
                      type="button"
                      className="context-round-row tabular"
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
            </ul>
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
        snapshotTasks={hub.selectedTree?.childSummaries ? [...hub.tasks, ...hub.selectedTree.childSummaries] : hub.tasks}
        snapshotTruncated={hub.snapshot?.tasksTruncated}
        onSelectTask={onSelect}
      />
      </div>
      {(showTimesCard || showUsageCard || execChips.length > 0) && (
        <div className="context-bottom">
          {showTimesCard && (
            <SurfaceCard tone="flat" className="context-metric-card" label="Execution timing">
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
              {timeSplit && (
                <div className="context-time-split" aria-label="Observed time breakdown">
                  <div className="context-time-ticks" aria-hidden="true">
                    {timeSplit.ticks.map((color, idx) => (
                      <i key={idx} style={{ background: color }} />
                    ))}
                  </div>
                  <ul className="context-time-split-cols">
                    {timeSplit.parts.map(({ label, ms, pct, color }) => (
                      <li key={label} style={{ borderColor: color }} title={`${label} · ${formatDurationMs(ms)} (${pct}%)`}>
                        <strong className="mono">{formatDurationMs(ms)}</strong>
                        <span>{label} {pct}%</span>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
            </SurfaceCard>
          )}
          {showUsageCard && task.rounds.usage && (
            <SurfaceCard tone="flat" className="context-metric-card" label="Token usage">
              <div className="context-metric-head">
                <span className="context-metric-label">Token usage</span>
                <span className="context-metric-total mono tabular" title={tokens === null ? undefined : `${formatCount(tokens)} tokens`}>
                  {usageSummary}{cacheHitPct != null ? ` · ${cacheHitPct}% cache` : ""}
                </span>
              </div>
              <div className="context-token-wrap" data-pressure={highContextPressure || undefined}>
                <TokenBar usage={task.rounds.usage} />
              </div>
              {highContextPressure && (
                <div className="context-pressure-note flex items-center justify-between gap-2">
                  <span>High context pressure · consider starting a fresh Task</span>
                  <button
                    type="button"
                    className="bench-copy"
                    onClick={() => onCopyText("Task ID", task.id)}
                  >
                    <Copy size={11} aria-hidden /> ID
                  </button>
                </div>
              )}
            </SurfaceCard>
          )}
          {execChips.length > 0 && (
            <dl className="context-exec-facts tabular" aria-label="Execution details">
              {execChips.map(chip => (
                <div key={`${chip.label}:${chip.value}`}>
                  <dt>{chip.label}</dt>
                  <dd className={chip.mono ? "mono" : undefined}>{chip.value}</dd>
                </div>
              ))}
            </dl>
          )}
        </div>
      )}
    </aside>
  );
}
