import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { ArrowDown, ArrowLeft, ArrowUp, Undo2 } from "lucide-react";
import type { WorkspaceHub } from "../state/workspaceHub";
import type { useWorkspaceNavigation } from "../state/useWorkspaceNavigation";
import { WorkbenchShell } from "./WorkbenchShell";
import { Tooltip } from "../shared/ui/Tooltip";
import { TaskActions } from "./taskDetail/TaskActions";
import { DetailErrorNotice } from "./taskDetail/DetailErrorNotice";
import { InlineExecutionDetails } from "./taskDetail/InlineExecutionDetails";
import { ResultAndArtifacts } from "./taskDetail/ResultAndArtifacts";
import { RoundHistoryView } from "./taskDetail/RoundHistoryView";
import { TaskContext } from "./taskDetail/TaskContext";

const modes = ["Deliverables", "Round history", "Activity"] as const;
type Mode = (typeof modes)[number];
interface Props {
  hub: WorkspaceHub;
  nav: ReturnType<typeof useWorkspaceNavigation>;
  onCopyText: (label: string, text: string) => void;
  onInspectWorkers: () => void;
  fallbackRef: RefObject<HTMLElement | null>;
}

export function TaskWorkbench({ hub, nav, fallbackRef, onCopyText, onInspectWorkers }: Props) {
  const { detailError, detailLoading, clientRef } = hub;
  const { reading, index, step, clearSelection } = nav;
  const id = reading?.id;
  const task = hub.selectedTask?.id === id ? hub.selectedTask : null;
  // A coordination Task has no Activity, Rounds, or Deliverable content to read.
  const coordination = task?.kind === "coordination";
  const [choice, setChoice] = useState<{ id: string; mode: Mode } | null>(null);
  const tabs = useRef<HTMLDivElement>(null);
  // Decide once on first detail, so a late Result cannot interrupt Activity reading.
  // A Task with a Result or delivered work starts on Deliverables; anything still
  // claimed or terminal without a Result starts on Activity. A finished Task with
  // no Result still prefers Deliverables to state the absence plainly.
  useLayoutEffect(() => {
    if (!task || task.kind === "coordination") {
      setChoice(null);
      return;
    }
    const d = task.deliverable;
    const result =
      d.result?.markdown.trim() ||
      d.links.length ||
      d.artifacts.length;
    const settles = task.status === "finished" || task.status === "cancelled";
    setChoice((previous) =>
      previous?.id === task.id
        ? previous
        : { id: task.id, mode: result ? modes[0] : settles ? modes[0] : modes[2] },
    );
  }, [task]);
  const mode = choice?.id === id ? choice?.mode : null;
  const total = reading?.order.length ?? 0;
  const changeMode = (next: Mode) => {
    if (id) setChoice({ id, mode: next });
  };
  return (
    <WorkbenchShell
      label="Task workbench"
      onClose={clearSelection}
      onStep={step}
      fallbackRef={fallbackRef}
      actions={task && <TaskActions key={task.id} archiveRevision={hub.archiveRevision} task={task} clientRef={clientRef} onCopyText={onCopyText} />}
      header={
        <>
          <div className="bench-nav">
            <button type="button" onClick={clearSelection} aria-label={`Back to ${reading?.origin}`}>
              <ArrowLeft size={15} />
              {reading?.origin}
            </button>
            {!!reading?.stack.length && (
              <button
                type="button"
                onClick={nav.back}
                title="Back to previous task"
                aria-label="Back to previous task"
              >
                <Undo2 size={14} />
                <span>Back to previous task</span>
              </button>
            )}
            <div className="bench-stepper">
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
              <span className="tabular">
                {index < 0 ? "—" : index + 1} / {total}
              </span>
            </div>
          </div>
          {!coordination && <div
            className="bench-modes"
            role="tablist"
            aria-label="Workbench views"
            ref={tabs}
            onKeyDown={(event) => {
              if (!mode) return;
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
                {item === "Activity" && task && <span className="tabular text-muted">{task.activityCount}</span>}
                {item === "Round history" && task && task.rounds.observed > 0 && (
                  <span className="tabular text-muted">{task.rounds.observed}</span>
                )}
              </button>
            ))}
          </div>}
        </>
      }
    >
      {detailError && (
        <DetailErrorNotice
          message={detailError}
          busy={detailLoading}
          onRetry={() => void hub.retrySelected()}
          onDismiss={task ? hub.clearDetailError : clearSelection}
        />
      )}
      {task && (mode || coordination) ? (
        <div className="bench-split min-h-0 flex-1" key={task.id}>
          <TaskContext
            task={task}
            hub={hub}
            onCopyText={onCopyText}
            onSelect={nav.related}
            onInspectWorkers={onInspectWorkers}
          />
          {coordination ? (
            <section className="bench-reader detail-body" aria-label="Coordination group">
              <div className="bench-column mx-auto flex min-h-full w-full flex-col px-4 py-6 md:px-8">
                <p className="reading-empty" role="status">
                  {task.subtree.total === 0
                    ? "No execution tasks in this group."
                    : `${task.subtree.total} execution ${task.subtree.total === 1 ? "task" : "tasks"} · ${task.subtree.finished} finished · ${task.subtree.cancelled} cancelled`}
                </p>
              </div>
            </section>
          ) : (
          <section className="bench-reader detail-body" role="tabpanel" aria-label={mode ?? undefined} key={mode}>
            <div className="bench-column mx-auto flex min-h-full w-full flex-col px-4 py-6 md:px-8">
              {mode === "Activity" && (
                <InlineExecutionDetails
                  task={task}
                  clientRef={clientRef}
                  activityHint={hub.activityHint}
                  onCopyText={onCopyText}
                />
              )}
              {mode === "Round history" && (
                <RoundHistoryView
                  task={task}
                  clientRef={clientRef}
                  activityHint={hub.activityHint}
                  onCopyText={onCopyText}
                />
              )}
              {mode === "Deliverables" && (
                <ResultAndArtifacts task={task} clientRef={clientRef} onCopyText={onCopyText} />
              )}
            </div>
          </section>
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
