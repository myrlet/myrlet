import "./taskDetail/raw-logs.css";
import "./taskDetail/task-workbench.css";
import { isPlainKey } from "../shared/ui/isPlainKey";
import { Activity, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { ArrowDown, ArrowLeft, ArrowUp, Undo2 } from "lucide-react";
import { sourceTitle } from "../model/taskRelations";
import { taskStateMeta } from "../format";
import { TaskStatusIcon } from "./StatusBadge";
import { hasResult } from "../model/taskResult";
import { isLiveState } from "../model/taskState";
import { cardRoundNumber } from "../model/triage";
import type { WorkspaceHub } from "../state/workspaceHub";
import type { useWorkspaceNavigation } from "../state/useWorkspaceNavigation";
import { DialogClose } from "../shared/ui/Dialog";
import { WorkbenchShell } from "./WorkbenchShell";
import { SelectionLine } from "../shared/ui/SelectionLine";
import { Tooltip } from "../shared/ui/Tooltip";
import { TaskActions } from "./taskDetail/TaskActions";
import { DetailErrorNotice } from "./taskDetail/DetailErrorNotice";
import { InlineExecutionDetails } from "./taskDetail/InlineExecutionDetails";
import { TaskOverview } from "./taskDetail/TaskOverview";
import { useRoundDetail, useTaskRoundHistory } from "../state/useRoundHistory";
import { RoundList } from "./taskDetail/RoundList";
import { hasTaskInstructions, TaskInstructions } from "./taskDetail/TaskInstructions";
import { RoundHistoryView } from "./taskDetail/RoundHistoryView";
import { reportPosition, useReportPosition } from "./taskDetail/useReportPosition";
import { TaskContext } from "./taskDetail/TaskContext";

const modes = ["Overview", "Activity"] as const;
type Mode = (typeof modes)[number];
interface RelationPosition {
  id: string;
  target: string;
  expanded: boolean;
  mode: Mode;
  round?: number;
  readerTop: number;
  contextTop: number;
  sharedTop: number;
}
interface Props {
  hub: WorkspaceHub;
  nav: ReturnType<typeof useWorkspaceNavigation>;
  onCopyText: (label: string, text: string) => void;
  onInspectWorkers: () => void;
  fallbackRef: RefObject<HTMLElement | null>;
  decisionQuestion?: string;
}

export function TaskWorkbench({ hub, nav, fallbackRef, onCopyText, onInspectWorkers, decisionQuestion }: Props) {
  const { detailError, detailLoading, clientRef } = hub;
  const { reading, index, clearSelection } = nav;
  const id = reading?.id;
  // Resizing can replace an Atlas card with a compact row while the dialog
  // owns focus. Resolve the original task in the new layout on dismissal.
  const source = useRef(reading?.origin === "Topology" ? id : null);
  const selected = hub.selectedTask?.id === id ? hub.selectedTask : null;
  // Keep only the outgoing view during a foreground navigation. Never promote
  // it to the new selection or let it survive a session or access change.
  const [outgoing, setOutgoing] = useState<{
    task: NonNullable<WorkspaceHub["selectedTask"]>;
    tree: WorkspaceHub["selectedTree"];
    client: typeof clientRef.current;
    access: number;
  } | null>(null);
  const previous = !selected && detailLoading && !detailError && outgoing &&
    outgoing.client === clientRef.current && outgoing.access === hub.accessRevision ? outgoing : null;
  const task = selected ?? previous?.task;
  const switching = !!previous;
  useLayoutEffect(() => {
    if (outgoing && !switching) setOutgoing(null);
  }, [outgoing, switching]);
  function holdView() {
    if (!selected) return;
    setOutgoing({ task: selected, tree: hub.selectedTree, client: clientRef.current, access: hub.accessRevision });
  }
  function step(delta: number) {
    if (index < 0 || !reading?.order[index + delta]) return;
    holdView();
    nav.step(delta);
  }
  // A coordination Task has no Activity, Rounds, or Deliverable content to read.
  const coordination = task?.kind === "coordination";
  const hasInstructions = task && hasTaskInstructions(task);
  const [choice, setChoice] = useState<{
    id: string;
    mode: Mode;
    round?: number;
    activityFilter?: "all";
    report?: ReturnType<typeof reportPosition>;
    roundPosition?: { number: number; position: ReturnType<typeof reportPosition> };
    expanded?: boolean;
  } | null>(null);
  const tabs = useRef<HTMLDivElement>(null);
  const split = useRef<HTMLDivElement>(null);
  // Mirror the relation stack, never storing a detached DOM subtree or
  // sharing the incoming Task's default view with its predecessor.
  const trail = useRef<RelationPosition[]>([]);
  const restoring = useRef<RelationPosition | null>(null);
  // Choose once per task. A new result or status update must not switch tabs.
  useLayoutEffect(() => {
    if (!task || task.kind === "coordination") {
      setChoice(null);
      return;
    }
    const restore = restoring.current;
    setChoice((previous) => {
      if (previous?.id === task.id) return previous;
      if (restore?.id === task.id) {
        return { id: task.id, mode: restore.mode, round: restore.round, expanded: restore.expanded };
      }
      const live = task.status === "starting" || task.status === "running" || task.status === "closing";
      return { id: task.id, mode: live ? "Activity" : "Overview" };
    });
  }, [task]);
  const mode = choice?.id === task?.id ? choice?.mode : null;
  // Preserve the rendered report after its first visit. The narrow layout
  // shares a scrollport with task context, desktop has an independent reader.
  const saved = choice?.report;
  const queueInReader = mode === "Overview" && task?.status === "queued" && !!clientRef.current;
  const blockersInReader = mode === "Overview" && task?.status === "held" && task.blockedBy.length > 0;
  const hasOutput = task && (hasResult(task) || task.deliverable.artifacts.length > 0 || task.deliverable.links.length > 0);
  const total = reading?.order.length ?? 0;
  const identity = task && !switching ? { title: sourceTitle(task), state: taskStateMeta(task) } : null;
  const selectedRound = choice?.id === task?.id ? choice?.round : undefined;
  const scoped = mode === "Activity" && selectedRound != null;
  const history = useTaskRoundHistory(task, clientRef);
  const roundRead = useRoundDetail({
    taskId: task?.id ?? null,
    number: selectedRound || null,
    clientRef,
    active: scoped,
    revision: task ? [task.updatedAtMs, task.rounds.settled, task.rounds.knownSteps, task.rounds.completedSteps].join(":") : 0,
  });
  const readerSelector = scoped ? ".round-history-detail"
    : `.bench-reader[aria-label="${coordination ? "Coordination group" : mode}"]`;
  const readingReport = mode === "Overview" || scoped;
  const savedRound = choice?.roundPosition?.number === selectedRound ? choice?.roundPosition?.position : undefined;
  useReportPosition(split, readingReport ? readerSelector : undefined, scoped ? savedRound : saved,
    scoped ? `${task?.id}/${selectedRound}` : task?.id);
  function visitRelation(next: string) {
    if (!reading || reading.id === next) return;
    const pane = split.current;
    trail.current[reading.stack.length] = {
      id: reading.id, target: next, mode: mode ?? "Activity",
      expanded: !!pane?.querySelector('.context-toggle[aria-expanded="true"]'),
      round: selectedRound,
      readerTop: pane?.querySelector<HTMLElement>(readerSelector)?.scrollTop ?? 0,
      contextTop: pane?.querySelector(".bench-context")?.scrollTop ?? 0,
      sharedTop: pane?.scrollTop ?? 0,
    };
    restoring.current = null;
    // The activated link becomes inert, then unmounts. Keep shortcuts local.
    pane?.closest<HTMLElement>(".bench")?.focus({ preventScroll: true });
    holdView();
    nav.related(next);
  }
  function returnToTask() {
    if (!reading) return;
    restoring.current = trail.current.splice(reading.stack.length - 1)[0] ?? null;
    split.current?.closest<HTMLElement>(".bench")?.focus({ preventScroll: true });
    holdView();
    nav.back();
  }
  useLayoutEffect(() => {
    const position = restoring.current;
    const pane = split.current;
    if (switching || !pane || !position || task?.id !== position.id) return;
    if (scoped && !roundRead.detail && !roundRead.error) return;
    restoring.current = null;
    const rail = pane.querySelector<HTMLElement>(".bench-context");
    if (rail) rail.scrollTop = position.contextTop;
    const trigger = Array.from(pane.querySelectorAll<HTMLButtonElement>("[data-relation-id]"))
      .find(button => button.dataset.relationId === position.target);
    trigger?.focus({ preventScroll: true });
    if (mode === "Activity" && !scoped) return;
    const body = pane.querySelector<HTMLElement>(readerSelector);
    if (body) body.scrollTop = position.readerTop;
    pane.scrollTop = position.sharedTop;
  }, [switching, mode, task?.id, roundRead.detail, roundRead.error, scoped, readerSelector]);
  function changeMode(next: Mode, round: number | null = selectedRound ?? null, activityFilter?: "all") {
    if (!id || (mode === next && (selectedRound ?? null) === round && !activityFilter)) return;
    restoring.current = null;
    const pane = split.current;
    const reader = readingReport && next !== mode ? pane?.querySelector<HTMLElement>(readerSelector) : null;
    const position = reader && pane ? reportPosition(reader, pane) : undefined;
    const report = mode === "Overview" && position ? position : saved;
    const roundPosition = scoped && position && round === selectedRound ? { number: selectedRound, position }
      : round === selectedRound ? choice?.roundPosition : undefined;
    if (pane) pane.scrollTop = 0;
    setChoice({ id, mode: next, round: round ?? undefined, report, roundPosition, activityFilter });
  }
  const planRound = task && cardRoundNumber(task, true);
  function openView(next: Mode, round?: number | null, filter?: "all") {
    changeMode(next, round, filter);
    tabs.current?.querySelectorAll("button")[modes.indexOf(next)]?.focus({ preventScroll: true });
  }
  return (
    <WorkbenchShell
      label="Task workbench"
      className="task-workbench"
      onClose={clearSelection}
      onStep={total > 1 && index >= 0 ? step : undefined}
      fallbackRef={source.current ? {
        get current() {
          const entry = Array.from(document.querySelectorAll<HTMLElement>(".atlas-node, .atlas-compact-row"))
            .find(node => node.dataset.taskId === source.current);
          const trigger = entry?.querySelector<HTMLElement>(".triage-open:enabled, .atlas-compact-select:enabled");
          return trigger ?? fallbackRef.current;
        },
      } : fallbackRef}
      actions={task && (
        <div inert={switching} className="flex items-center">
          <TaskActions key={task.id} archiveRevision={hub.archiveRevision} task={task} clientRef={clientRef} onCopyText={onCopyText} />
        </div>
      )}
      header={
        <>
          <div className="bench-nav">
            {reading?.origin === "List" ? (
              <button type="button" onClick={nav.returnToOrigin} aria-label="Back to List">
                <ArrowLeft size={15} /><span>List</span>
              </button>
            ) : (
              <DialogClose aria-label={`Back to ${reading?.origin}`}>
                <ArrowLeft size={15} /><span>{reading?.origin}</span>
              </DialogClose>
            )}
            {total > 1 && index >= 0 && <div className="bench-stepper">
              <Tooltip label="Previous task (K)">
                <button type="button" aria-label="Previous task" disabled={index <= 0} onClick={() => step(-1)}>
                  <ArrowUp size={14} />
                </button>
              </Tooltip>
              <Tooltip label="Next task (J)">
                <button
                  type="button"
                  aria-label="Next task"
                  disabled={index < 0 || index >= total - 1}
                  onClick={() => step(1)}
                >
                  <ArrowDown size={14} />
                </button>
              </Tooltip>
              <span className="tabular">{index + 1} / {total}</span>
            </div>}
            {!!reading?.stack.length && (
              <button
                type="button"
                onClick={returnToTask}
                title="Back to previous task"
                aria-label="Back to previous task"
              >
                <Undo2 size={14} />
                <span>Back to previous task</span>
              </button>
            )}
          </div>
          {identity && (
            <h2 className="bench-current-task" title={identity.title}>
              <TaskStatusIcon status={identity.state.tone} size={14} />
              <span>{identity.state.label} · {identity.title}</span>
            </h2>
          )}
          {!coordination && <div
            className="bench-modes"
            role="tablist"
            inert={switching}
            aria-label="Workbench views"
            ref={tabs}
            onKeyDown={(event) => {
              if (!mode || !isPlainKey(event)) return;
              const i = modes.indexOf(mode);
              const next =
                event.key === "ArrowLeft"
                  ? (i + modes.length - 1) % modes.length
                  : event.key === "ArrowRight"
                    ? (i + 1) % modes.length
                    : { Home: 0, End: modes.length - 1 }[event.key];
              if (next === undefined) return;
              event.preventDefault();
              changeMode(modes[next]);
              tabs.current?.querySelectorAll("button")[next]?.focus();
            }}
          >
            <SelectionLine value={mode ?? null} />
            {modes.map((item) => (
              <button
                key={item}
                type="button"
                role="tab"
                disabled={!task}
                aria-selected={mode === item}
                tabIndex={mode === item ? 0 : -1}
                onClick={() => changeMode(item)}
              >
                {item}
                {item === "Activity" && task && task.activityCount > 0 && <span className="tabular text-muted">{task.activityCount}</span>}
              </button>
            ))}
          </div>}
          {decisionQuestion && reading?.origin === "Inbox" && !reading.stack.length && !switching && (
            <p
              className="bench-question col-span-full order-5 m-0 max-h-none min-w-0 basis-full truncate bg-transparent p-0 text-[length:var(--type-fact)] leading-snug"
              title={decisionQuestion}
            >
              <strong>Inbox</strong> {decisionQuestion}
            </p>
          )}
        </>
      }
    >
      {switching && <span role="status" className="bench-switching">Loading task…</span>}
      {detailError && (
        <DetailErrorNotice
          message={detailError}
          busy={detailLoading}
          onRetry={() => void hub.retrySelected()}
          onDismiss={task ? hub.clearDetailError : clearSelection}
        />
      )}
      {task && (mode || coordination) ? (
        <div ref={split} className="bench-split" key={task.id} inert={switching} aria-busy={switching || undefined}>
          <TaskContext
            task={task}
            hub={previous ? { ...hub, selectedTree: previous.tree } : hub}
            onCopyText={onCopyText}
            blockersInReader={blockersInReader}
            queueInReader={queueInReader}
            initiallyExpanded={choice?.expanded}
            cancellationInReader={mode === "Overview" && task.status === "cancelled"}
            compact={!coordination}
            onSelect={visitRelation}
            onOpenPlan={planRound && !(scoped && selectedRound === planRound) ? () => openView("Activity", planRound) : undefined}
            onInspectWorkers={onInspectWorkers}
            overviewRounds={history.rounds}
          />
          {coordination ? (
            <section className="bench-reader detail-body" aria-label="Coordination group">
              <div className="bench-column mx-auto flex min-h-full w-full flex-col px-4 py-6 md:px-8">
                <p className="reading-empty" role="status">
                  {task.subtree.total === 0
                    ? "No execution tasks in this group."
                    : `${task.subtree.total} execution ${task.subtree.total === 1 ? "task" : "tasks"} · ${task.subtree.finished} finished · ${task.subtree.cancelled} cancelled`}
                </p>
                {hasInstructions && <TaskInstructions task={task} onCopyText={onCopyText} />}
              </div>
            </section>
          ) : (
            <>
              {(mode === "Overview" || saved) && (
                <Activity mode={mode === "Overview" ? "visible" : "hidden"}>
                  <section className="bench-reader detail-body" role="tabpanel" aria-label="Overview">
                    <TaskOverview task={task} hub={hub} active={mode === "Overview"} hasOutput={!!hasOutput}
                      rounds={history.rounds}
                      onCopyText={onCopyText} onSelect={visitRelation} onInspectWorkers={onInspectWorkers}
                      openActivity={round => openView("Activity", round ?? null, "all")} />
                  </section>
                </Activity>
              )}
              {mode === "Activity" && (
                <section className="bench-reader detail-body" role="tabpanel" aria-label="Activity" data-scoped={scoped || undefined}>
                  {task.rounds.observed > 0 && (
                    <div className="activity-round-strip">
                      <RoundList
                        task={task}
                        history={history}
                        active={scoped}
                        selectedNumber={selectedRound ?? task.rounds.observed}
                        selectedDetail={roundRead.detail}
                        select={round => changeMode("Activity", round)}
                        selectAll={() => changeMode("Activity", null)}
                      />
                    </div>
                  )}
                  {scoped ? (
                    <RoundHistoryView task={task} read={roundRead} available={clientRef.current !== null}
                      selectedNumber={selectedRound} rounds={history.rounds} clientRef={clientRef}
                      activityHint={hub.activityHint} onLatest={() => openView("Activity", task.rounds.observed)}
                      onCopyText={onCopyText} />
                  ) : (
                    <div className="bench-column mx-auto flex min-h-full w-full flex-col px-4 pt-1 pb-6 md:px-8">
                      <InlineExecutionDetails
                        initialFilter={choice?.activityFilter}
                        rounds={history.rounds}
                        task={task}
                        clientRef={clientRef}
                        activityHint={hub.activityHint}
                        fallback={isLiveState(task) && (hasOutput || hasInstructions) ? {
                          label: hasOutput ? "View deliverables" : "View instructions",
                          text: hasOutput ? task.deliverable.result?.markdown ?? "" : task.task.prompt,
                          open: () => openView("Overview"),
                        } : undefined}
                        onCopyText={onCopyText}
                      />
                    </div>
                  )}
                </section>
              )}
            </>
          )}
        </div>
      ) : (
        !detailError && (
          <p className="reading-empty" role="status">
            Loading task…
          </p>
        )
      )}
    </WorkbenchShell>
  );
}
