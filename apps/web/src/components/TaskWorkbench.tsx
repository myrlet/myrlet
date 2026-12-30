import "./taskDetail/raw-logs.css";
import "./taskDetail/task-workbench.css";
import { isPlainKey } from "../shared/ui/isPlainKey";
import { Activity, useEffect, useId, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { ArrowDown, ArrowLeft, ArrowUp, Undo2 } from "lucide-react";
import { sourceTitle } from "../model/taskRelations";
import { taskStateMeta } from "../format";
import { TaskStatusIcon } from "./StatusBadge";
import { hasResult } from "../model/taskResult";
import { isLiveState } from "../model/taskState";
import { cardRoundNumber } from "../model/triage";
import type { TaskRecord } from "../api/types";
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
import { useTaskRoundHistory } from "../state/useRoundHistory";
import { hasTaskInstructions } from "./taskDetail/TaskInstructions";
import { reportPosition, useReportPosition } from "./taskDetail/useReportPosition";
import { ContextDivider } from "./taskDetail/ContextDivider";
import { TaskContext } from "./taskDetail/TaskContext";

const modes = ["Overview", "Activity"] as const;
type Mode = (typeof modes)[number];
interface ViewChoice {
  id: string;
  mode: Mode;
  round?: number;
  activityFilter?: "all";
  report?: ReturnType<typeof reportPosition>;
  expanded?: boolean;
}

function initialView({ id, status }: TaskRecord, search: string): ViewChoice {
  const params = new URLSearchParams(search);
  const matches = params.get("task") === id;
  const tab = matches ? params.get("tab") : null;
  const round = matches ? Number(params.get("round")) : 0;
  // Idle claims open on Overview between rounds.
  const executing = status === "starting" || status === "running" || status === "closing";
  const requested = modes.find((mode) => mode.toLowerCase() === tab);
  return {
    id,
    mode: requested ?? (executing ? "Activity" : "Overview"),
    round: Number.isInteger(round) && round > 0 ? round : undefined,
  };
}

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
  const source = useRef(reading?.origin === "Topology" || reading?.origin === "List" ? id : null);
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
  const [choice, setChoice] = useState<ViewChoice | null>(null);
  const panelId = useId();
  const tabs = useRef<HTMLDivElement>(null);
  const split = useRef<HTMLDivElement>(null);
  // Mirror the relation stack, never storing a detached DOM subtree or
  // sharing the incoming Task's default view with its predecessor.
  const trail = useRef<RelationPosition[]>([]);
  const restoring = useRef<RelationPosition | null>(null);
  // Choose once per task. A new result or status update must not switch tabs.
  useLayoutEffect(() => {
    if (!task) {
      setChoice(null);
      return;
    }
    const restore = restoring.current;
    setChoice((previous) => {
      if (previous?.id === task.id) return previous;
      if (restore?.id === task.id) {
        return { id: task.id, mode: restore.mode, round: restore.round, expanded: restore.expanded };
      }
      return initialView(task, window.location.search);
    });
  }, [task]);
  const view = choice?.id === task?.id
    ? choice
    : task
      ? (restoring.current?.id === task.id
          ? { id: task.id, mode: restoring.current.mode, round: restoring.current.round, expanded: restoring.current.expanded }
          : initialView(task, typeof window !== "undefined" ? window.location.search : ""))
      : null;
  const mode = view?.mode;
  const selectedRound = view?.round;
  const visitedActivity = useRef<string | null>(null);
  if (task && mode === "Activity") visitedActivity.current = task.id;
  else if (!task || (visitedActivity.current && visitedActivity.current !== task.id)) visitedActivity.current = null;
  useEffect(() => {
    if (typeof window === "undefined" || !task || !mode) return;
    try {
      const url = new URL(window.location.href);
      if (url.searchParams.get("task") !== task.id) return;
      if (mode === "Activity") url.searchParams.set("tab", "activity");
      else url.searchParams.delete("tab");
      if (selectedRound != null && selectedRound > 0) url.searchParams.set("round", String(selectedRound));
      else url.searchParams.delete("round");
      const next = `${url.pathname}${url.search}${url.hash}`;
      const current = `${window.location.pathname}${window.location.search}${window.location.hash}`;
      if (next !== current) window.history.replaceState(null, "", next);
    } catch {
      // Ignore history errors in restricted environments.
    }
  }, [task, mode, selectedRound]);
  // Preserve the rendered report after its first visit. The narrow layout
  // shares a scrollport with task context, desktop has an independent reader.
  const saved = view?.report;
  const readingReport = mode === "Overview";
  const queueInReader = readingReport && task?.status === "queued" && !!clientRef.current;
  const blockersInReader = readingReport && task?.status === "held" && task.blockedBy.length > 0;
  const hasOutput = task && (hasResult(task) || task.deliverable.artifacts.length > 0 || task.deliverable.links.length > 0);
  const total = reading?.order.length ?? 0;
  const canStep = total > 1 && index >= 0;
  const identity = selected && { title: sourceTitle(selected), state: taskStateMeta(selected.status) };
  const history = useTaskRoundHistory(task, clientRef);
  const readerSelector = `.bench-reader[aria-label="${mode}"]`;
  useReportPosition(split, readingReport ? readerSelector : undefined, saved, task?.id);
  function navigateRelation(navigate: () => void) {
    // The activated link becomes inert, then unmounts. Keep shortcuts local.
    split.current?.closest<HTMLElement>(".bench")?.focus({ preventScroll: true });
    holdView();
    navigate();
  }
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
    navigateRelation(() => nav.related(next));
  }
  function returnToTask() {
    if (!reading) return;
    restoring.current = trail.current.splice(reading.stack.length - 1)[0] ?? null;
    navigateRelation(nav.back);
  }
  useLayoutEffect(() => {
    const position = restoring.current;
    const pane = split.current;
    if (switching || !pane || !position || task?.id !== position.id) return;
    restoring.current = null;
    const rail = pane.querySelector<HTMLElement>(".bench-context");
    if (rail) rail.scrollTop = position.contextTop;
    const trigger = Array.from(pane.querySelectorAll<HTMLButtonElement>("[data-relation-id]"))
      .find(button => button.dataset.relationId === position.target);
    trigger?.focus({ preventScroll: true });
    if (mode === "Activity") return;
    const body = pane.querySelector<HTMLElement>(readerSelector);
    if (body) body.scrollTop = position.readerTop;
    pane.scrollTop = position.sharedTop;
  }, [switching, mode, task?.id, readerSelector]);
  function changeMode(next: Mode, round: number | null = selectedRound ?? null, activityFilter?: "all") {
    if (!id || (mode === next && (selectedRound ?? null) === round && !activityFilter)) return;
    restoring.current = null;
    const pane = split.current;
    const reader = readingReport && next !== mode ? pane?.querySelector<HTMLElement>(readerSelector) : null;
    const report = reader && pane ? reportPosition(reader, pane) : saved;
    if (pane) pane.scrollTop = 0;
    setChoice({ id, mode: next, round: round ?? undefined, report, activityFilter });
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
      onStep={canStep ? step : undefined}
      fallbackRef={source.current ? {
        get current() {
          const entry = Array.from(document.querySelectorAll<HTMLElement>(".atlas-node, .atlas-compact-row, .grouped-task-row"))
            .find(node => node.dataset.taskId === source.current);
          if (entry?.matches(".grouped-task-row")) return entry;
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
            {reading?.origin === "Finder" ? (
              <button type="button" onClick={nav.returnToOrigin} aria-label="Back to Finder">
                <ArrowLeft size={15} /><span>Finder</span>
              </button>
            ) : (
              <DialogClose aria-label={`Back to ${reading?.origin}`}>
                <ArrowLeft size={15} /><span>{reading?.origin}</span>
              </DialogClose>
            )}
            {canStep && <div className="bench-stepper">
              <Tooltip label="Previous task (K)">
                <button type="button" aria-label="Previous task" disabled={index <= 0} onClick={() => step(-1)}>
                  <ArrowUp size={14} />
                </button>
              </Tooltip>
              <Tooltip label="Next task (J)">
                <button
                  type="button"
                  aria-label="Next task"
                  disabled={index >= total - 1}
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
              <TaskStatusIcon status={identity.state.tone} />
              <span>{identity.state.label} · {identity.title}</span>
            </h2>
          )}
          <div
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
                aria-controls={task && mode === item ? `${panelId}-${item}` : undefined}
                aria-selected={mode === item}
                tabIndex={mode === item ? 0 : -1}
                onClick={() => changeMode(item)}
              >
                {item}
                {item === "Activity" && task && task.activityCount > 0 && <span className="tabular text-muted">{task.activityCount}</span>}
              </button>
            ))}
          </div>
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
      {task && mode ? (
        <div ref={split} className="bench-split" key={task.id} inert={switching} aria-busy={switching || undefined}>
          <TaskContext
            task={task}
            hub={previous ? { ...hub, selectedTree: previous.tree } : hub}
            onCopyText={onCopyText}
            blockersInReader={blockersInReader}
            queueInReader={queueInReader}
            initiallyExpanded={view?.expanded}
            cancellationInReader={readingReport && task.status === "cancelled"}
            compact
            onSelect={visitRelation}
            onOpenPlan={planRound ? () => openView("Activity", planRound) : undefined}
            onSelectRound={round => openView("Activity", round)}
            onInspectWorkers={onInspectWorkers}
            overviewRounds={history.rounds}
            selectedRound={selectedRound}
            hasMoreRounds={history.hasMore}
            loadingMoreRounds={history.loadingMore}
            onLoadMoreRounds={history.loadMore}
          />
          <ContextDivider />
          {(readingReport || saved) && (
            <Activity mode={readingReport ? "visible" : "hidden"}>
              <section className="bench-reader detail-body" role="tabpanel" id={`${panelId}-Overview`} aria-label="Overview">
                <TaskOverview task={task} hub={hub} active={readingReport} hasOutput={!!hasOutput}
                  rounds={history.rounds}
                  onCopyText={onCopyText} onSelect={visitRelation} onInspectWorkers={onInspectWorkers}
                  openActivity={round => openView("Activity", round ?? null, "all")} />
              </section>
            </Activity>
          )}
          {(mode === "Activity" || (visitedActivity.current === task.id && task.activityCount > 0)) && (
            <Activity mode={mode === "Activity" ? "visible" : "hidden"}>
              <section className="bench-reader detail-body" role="tabpanel" id={`${panelId}-Activity`} aria-label="Activity">
                <div className="bench-column mx-auto flex min-h-full w-full flex-col px-4 pt-2 pb-6 md:px-8">
                  <InlineExecutionDetails
                    round={selectedRound}
                    roundBar={selectedRound != null && <div className="flex items-center gap-2 text-secondary">
                      <span className="tabular">Round {selectedRound}</span>
                      <button type="button" className="bench-copy" onClick={() => openView("Activity", null, "all")}>
                        All rounds
                      </button>
                    </div>}
                    initialFilter={view?.activityFilter}
                    rounds={history.rounds}
                    task={task}
                    clientRef={clientRef}
                    activityHint={hub.activityHint}
                    fallback={isLiveState(task) && (hasOutput || hasTaskInstructions(task)) ? {
                      label: hasOutput ? "View deliverables" : "View instructions",
                      text: hasOutput ? task.deliverable.result?.markdown ?? "" : task.task.prompt,
                      open: () => openView("Overview"),
                    } : undefined}
                    onCopyText={onCopyText}
                  />
                </div>
              </section>
            </Activity>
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
