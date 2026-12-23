import "./taskDetail/task-detail.css";
import "./taskDetail/DetailSection.css";
import "./taskDetail/TaskDiagnostics.css";
import "./taskDetail/raw-logs.css";
import "./taskDetail/execution-feedback.css";
import "../styles/round-history.css";
import "./taskDetail/context.css";
import "./taskDetail/task-workbench.css";
import { isPlainKey } from "../shared/ui/isPlainKey";
import { Activity, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { Activity as ActivityIcon, ArrowDown, ArrowLeft, ArrowUp, History, Undo2 } from "lucide-react";
import { sourceTitle } from "../model/taskRelations";
import { taskStateMeta } from "../format";
import { TaskStatusIcon } from "./StatusBadge";
import { hasResult } from "../model/taskResult";
import { isLiveState, isTaskTerminal } from "../model/taskState";
import type { WorkspaceHub } from "../state/workspaceHub";
import type { useWorkspaceNavigation } from "../state/useWorkspaceNavigation";
import { DialogClose } from "../shared/ui/Dialog";
import { WorkbenchShell } from "./WorkbenchShell";
import { SelectionLine } from "../shared/ui/SelectionLine";
import { Tooltip } from "../shared/ui/Tooltip";
import { TaskActions } from "./taskDetail/TaskActions";
import { DetailErrorNotice } from "./taskDetail/DetailErrorNotice";
import { InlineExecutionDetails } from "./taskDetail/InlineExecutionDetails";
import { ExecutionRecord } from "./taskDetail/ExecutionRecord";
import { ResultAndArtifacts } from "./taskDetail/ResultAndArtifacts";
import { useRoundDetail, useTaskRoundHistory } from "../state/useRoundHistory";
import { QueueDiagnostic } from "./taskDetail/QueueDiagnostic";
import { RoundList } from "./taskDetail/RoundList";
import { hasTaskInstructions, TaskInstructions } from "./taskDetail/TaskInstructions";
import { RoundHistoryView } from "./taskDetail/RoundHistoryView";
import { BlockerDiagnostic, CancellationDiagnostic } from "./taskDetail/TaskDiagnostics";
import { reportPosition, useReportPosition } from "./taskDetail/useReportPosition";
import { TaskContext } from "./taskDetail/TaskContext";

const executionModes = ["Deliverables", "Round history", "Activity"] as const;
type Mode = (typeof executionModes)[number] | "Instructions";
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
  const inline = task?.kind === "execution" && isTaskTerminal(task) && task.status !== "cancelled" &&
    (task.rounds.observed > 0 || task.activityCount > 0);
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
  const hasInstructions = task && (task.status === "draft" || hasTaskInstructions(task));
  const modes: readonly Mode[] = hasInstructions ? [...executionModes, "Instructions"] : executionModes;
  const [choice, setChoice] = useState<{
    id: string;
    mode: Mode;
    round?: number;
    activityFilter?: "all";
    focusSeq?: number;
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
      if (previous?.id === task.id && (previous.mode !== "Instructions" || hasInstructions)) return previous;
      if (restore?.id === task.id && (restore.mode !== "Instructions" || hasInstructions)) {
        return { id: task.id, mode: restore.mode, round: restore.round, expanded: restore.expanded };
      }
      if (task.status === "draft" && hasInstructions) return { id: task.id, mode: "Instructions" };
      return { id: task.id, mode: isTaskTerminal(task) ? "Deliverables" : "Activity" };
    });
  }, [task, hasInstructions]);
  const mode = choice?.id === task?.id ? choice?.mode : null;
  // Preserve the rendered report after its first visit. The narrow layout
  // shares a scrollport with task context, desktop has an independent reader.
  const saved = choice?.report;
  const showBlockers = task?.status === "held" && task.activityCount === 0 && task.blockedBy.length > 0;
  const showQueue = task?.status === "queued" && task.activityCount === 0 && !!clientRef.current;
  const queueInReader = mode === "Activity" && showQueue;
  const activityLabel = showBlockers ? "Blockers" : showQueue ? "Queue" : "Activity";
  const blockersInReader = mode === "Activity" && showBlockers;
  const hasOutput = task && (hasResult(task) || task.deliverable.artifacts.length > 0 || task.deliverable.links.length > 0);
  const cancelledWithoutOutput = task?.status === "cancelled" && !hasOutput;
  const total = reading?.order.length ?? 0;
  const identity = task && !switching ? { title: sourceTitle(task), state: taskStateMeta(task) } : null;
  const selectedRound = choice?.round ?? task?.rounds.current ?? task?.rounds.observed ?? 0;
  const history = useTaskRoundHistory(task, clientRef);
  const roundRead = useRoundDetail({
    taskId: task?.id ?? null,
    number: selectedRound || null,
    clientRef,
    active: mode === "Round history",
    revision: task ? [task.updatedAtMs, task.rounds.settled, task.rounds.knownSteps, task.rounds.completedSteps].join(":") : 0,
  });
  const readerSelector = mode === "Round history" ? ".round-history-detail"
    : `.bench-reader[aria-label="${coordination ? "Coordination group" : mode === "Activity" ? activityLabel : mode}"]`;
  const readingReport = mode === "Deliverables" || mode === "Round history";
  const savedRound = choice?.roundPosition?.number === selectedRound ? choice.roundPosition.position : undefined;
  useReportPosition(split, readingReport ? readerSelector : undefined, mode === "Round history" ? savedRound : saved,
    mode === "Round history" ? `${task?.id}/${selectedRound}` : task?.id);
  function visitRelation(next: string) {
    if (!reading || reading.id === next) return;
    const pane = split.current;
    trail.current[reading.stack.length] = {
      id: reading.id, target: next, mode: mode ?? "Activity",
      expanded: !!pane?.querySelector('.context-toggle[aria-expanded="true"]'),
      round: mode === "Round history" ? selectedRound : choice?.round,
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
    if (mode === "Round history" && !roundRead.detail && !roundRead.error) return;
    restoring.current = null;
    const rail = pane.querySelector<HTMLElement>(".bench-context");
    if (rail) rail.scrollTop = position.contextTop;
    const trigger = Array.from(pane.querySelectorAll<HTMLButtonElement>("[data-relation-id]"))
      .find(button => button.dataset.relationId === position.target);
    trigger?.focus({ preventScroll: true });
    if (mode === "Activity" && !showBlockers) return;
    const body = pane.querySelector<HTMLElement>(readerSelector);
    if (body) body.scrollTop = position.readerTop;
    pane.scrollTop = position.sharedTop;
  }, [switching, mode, task?.id, roundRead.detail, roundRead.error, showBlockers, readerSelector]);
  const changeMode = (next: Mode, round = choice?.round, activityFilter?: "all", focusSeq?: number) => {
    restoring.current = null;
    const pane = split.current;
    const reader = readingReport && next !== mode ? pane?.querySelector<HTMLElement>(readerSelector) : null;
    const position = reader && pane ? reportPosition(reader, pane) : undefined;
    const report = mode === "Deliverables" && position ? position : saved;
    const roundPosition = mode === "Round history" && position ? { number: selectedRound, position }
      : round != null && round !== selectedRound ? undefined : choice?.roundPosition;
    // On phones the rail and the reader share a scrollport. Leave the Activity
    // reader's own follow/restore behavior in control when returning to it.
    if (split.current && (next !== "Activity" || showBlockers) && (next !== mode || (round != null && round !== selectedRound))) {
      split.current.scrollTop = 0;
    }
    if (id) setChoice({ id, mode: next, round, report, roundPosition, activityFilter, focusSeq });
  };
  const currentRound = task?.rounds.current;
  function openView(next: Mode, round?: number, activityFilter?: "all", focusSeq?: number) {
    changeMode(next, round, activityFilter, focusSeq);
    tabs.current?.querySelectorAll("button")[modes.indexOf(next)]?.focus({ preventScroll: true });
  }
  function openPlan() {
    if (currentRound == null) return;
    openView("Round history", currentRound);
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
                {item === "Activity" ? activityLabel : item}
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
        <div ref={split} data-rounds={mode === "Round history" || undefined} className="bench-split" key={task.id} inert={switching} aria-busy={switching || undefined}>
          <TaskContext
            task={task}
            hub={previous ? { ...hub, selectedTree: previous.tree } : hub}
            onCopyText={onCopyText}
            blockersInReader={blockersInReader}
            queueInReader={queueInReader}
            initiallyExpanded={choice?.expanded}
            cancellationInReader={cancelledWithoutOutput && mode === "Deliverables"}
            compact={
              mode === "Round history" || blockersInReader || queueInReader || isLiveState(task) ||
              (task.kind === "execution" && isTaskTerminal(task))
            }
            onSelect={visitRelation}
            onOpenPlan={mode === "Round history" && selectedRound === currentRound ? undefined : openPlan}
            onInspectWorkers={onInspectWorkers}
          >
            {!coordination && task.rounds.observed > 0 && (
              <RoundList
                task={task}
                history={history}
                active={mode === "Round history"}
                selectedNumber={selectedRound}
                selectedDetail={roundRead.detail}
                select={(round) => changeMode("Round history", round)}
              />
            )}
          </TaskContext>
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
              <Activity mode={mode === "Round history" ? "visible" : "hidden"}>
                <section className="bench-reader detail-body" role="tabpanel" aria-label="Round history">
                  <RoundHistoryView
                    task={task}
                    read={roundRead}
                    available={clientRef.current !== null}
                    selectedNumber={selectedRound}
                    rounds={history.rounds}
                    clientRef={clientRef}
                    activityHint={hub.activityHint}
                    onLatest={() => {
                      setChoice({ id: task.id, mode: "Round history", report: saved });
                      tabs.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.focus({ preventScroll: true });
                    }}
                    onCopyText={onCopyText}
                  />
                </section>
              </Activity>
              {(mode === "Deliverables" || saved) && (
                <Activity mode={mode === "Deliverables" ? "visible" : "hidden"}>
                  <section className="bench-reader detail-body" role="tabpanel" aria-label="Deliverables">
                    <div className="bench-column mx-auto flex min-h-full w-full flex-col px-4 py-6 md:px-8">
                      {cancelledWithoutOutput ? (
                        <section className="cancelled-output" aria-label="Cancellation details">
                          <CancellationDiagnostic task={task} />
                          <p>No deliverables recorded.</p>
                          <div className="cancelled-output-links">
                            {task.rounds.observed > 0 && (
                              <button type="button" className="task-section-link" onClick={() => openView("Round history", task.rounds.observed)}>
                                <History size={14} aria-hidden />View last round
                              </button>
                            )}
                            {task.activityCount > 0 && (
                              <button type="button" className="task-section-link" onClick={() => openView("Activity")}>
                                <ActivityIcon size={14} aria-hidden />View activity
                              </button>
                            )}
                          </div>
                        </section>
                      ) : inline && !hasOutput ? <p className="reading-empty-record" role="status">No deliverables recorded.</p>
                        : <ResultAndArtifacts task={task} clientRef={clientRef} onCopyText={onCopyText} />}
                      {inline && <ExecutionRecord key={task.id} task={task} history={history} clientRef={clientRef} onCopyText={onCopyText}
                        hint={hub.activityHint} openRound={number => openView("Round history", number)} openActivity={seq => openView("Activity", undefined, "all", seq)} />}
                    </div>
                  </section>
                </Activity>
              )}
              {(mode === "Activity" || mode === "Instructions") && (
                <section className="bench-reader detail-body" role="tabpanel" aria-label={mode === "Activity" ? activityLabel : mode} key={mode}>
                  <div className={`bench-column mx-auto flex min-h-full w-full flex-col px-4 md:px-8 ${
                    mode === "Activity" && !blockersInReader && !queueInReader ? "pt-1 pb-6" : "py-6"
                  }`}>
                    {queueInReader ? (
                      <QueueDiagnostic task={task} hub={hub} onInspect={onInspectWorkers} />
                    ) : blockersInReader ? (
                      <BlockerDiagnostic
                        task={task}
                        snapshots={hub.tasks}
                        tree={hub.selectedTree}
                        onSelect={visitRelation}
                        connected={hub.connection === "connected"}
                      />
                    ) : mode === "Instructions" ? (
                      <TaskInstructions task={task} onCopyText={onCopyText} />
                    ) : (
                      <InlineExecutionDetails
                        initialFilter={choice?.activityFilter}
                        focusSeq={choice?.focusSeq}
                        rounds={history.rounds}
                        task={task}
                        clientRef={clientRef}
                        activityHint={hub.activityHint}
                        fallback={isLiveState(task) && (hasOutput || hasInstructions) ? {
                          label: hasOutput ? "View deliverables" : "View instructions",
                          text: hasOutput ? task.deliverable.result?.markdown ?? "" : task.task.prompt,
                          open: () => openView(hasOutput ? "Deliverables" : "Instructions"),
                        } : undefined}
                        onCopyText={onCopyText}
                      />
                    )}
                  </div>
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
