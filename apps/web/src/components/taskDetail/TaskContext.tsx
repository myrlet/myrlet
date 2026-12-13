import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { MarkdownText } from "./MarkdownText";
import { formatDuration } from "../../format";
import { Copy } from "lucide-react";
import type { TaskRecord } from "../../api/types";
import { cancelAnswer } from "../../model/taskPresentation";
import { useTaskPresentation } from "../../state/TaskCardFacts";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { TaskStatusBadge } from "../StatusBadge";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { DetailSection } from "./DetailSection";
import { PlanSection } from "./ExecutionPlan";
import { TaskRelatedResources } from "./TaskRelatedResources";
import { isRelated, taskDeliverables } from "../../model/taskDeliverables";
import { Relations } from "./OverviewRelations";
import { BlockerDiagnostic, CapabilityDiagnostic } from "./TaskDiagnostics";

export function TaskContext({
  task,
  hub,
  onCopyText,
  onSelect,
  onInspectWorkers,
}: {
  task: TaskRecord;
  hub: WorkspaceHub;
  onCopyText: (label: string, text: string) => void;
  onSelect: (id: string) => void;
  onInspectWorkers: () => void;
}) {
  const related = useMemo(() => taskDeliverables(task).filter(isRelated), [task]);
  const m = useTaskPresentation(task);
  const connected = hub.connection === "connected";
  const executor = m.executorKind && harnessName(m.executorKind);
  const running =
    connected && task.status === "dispatched" && task.run?.startedAtMs != null && task.run.endedAtMs == null;
  const duration = running ? formatDuration(task.run?.startedAtMs, m.nowMs) : m.duration;
  const routing = [
    ["Worker", m.worker.kind === "preferred" ? `Pref ${m.worker.label}` : m.worker.label],
    ["Executor", executor],
    ["Model", task.run?.model ?? task.task.execution.preferredModel],
    ["Timeout", m.timeout],
    ["Capabilities", m.requiredCapabilities.join(", ")],
  ];
  return (
    <aside
      className="bench-context min-w-0 overflow-y-auto border-line p-4 md:border-r md:p-5"
      aria-label="Task context"
    >
      <header>
        <h2>{m.title}</h2>
        <div className="bench-facts">
          <TaskStatusBadge status={task.status} compact />
          {m.executorKind && (
            <span className="bench-executor">
              <HarnessGlyph kind={m.executorKind} />
              {executor}
            </span>
          )}
          <span>{[duration, m.relativeTime].filter(Boolean).join(" · ")}</span>
          {m.archived && <span>Archived</span>}
        </div>
        <button
          className="bench-id mono"
          type="button"
          aria-label="Copy Task ID"
          title={task.id}
          onClick={() => onCopyText("Task ID", task.id)}
        >
          <span className="truncate">{task.id}</span>
          <Copy size={12} />
        </button>
      </header>
      {!connected && <p role="status">Reconnecting · Last known task data</p>}
      {m.status === "queued" && (
        <CapabilityDiagnostic
          required={m.requiredCapabilities}
          workers={hub.workers}
          onInspect={onInspectWorkers}
        />
      )}
      {m.status === "held" && (
        <BlockerDiagnostic
          task={task}
          snapshots={hub.tasks}
          tree={hub.selectedTree}
          onSelect={onSelect}
          connected={connected}
        />
      )}
      {m.status === "cancelled" && (
        <div className="task-diagnostic">
          {cancelAnswer(task.cancelState)}
          {task.cancelReason && <p>{task.cancelReason}</p>}
        </div>
      )}
      {m.status === "dispatched" && m.worker.online === false && <p>Worker offline · Last observed</p>}
      {task.run?.endOutcome && task.run.endOutcome !== "completed" && (
        <p>Last Harness turn {task.run.endOutcome}</p>
      )}
      {!!task.progress?.length && (
        <PlanSection steps={task.progress} status={task.status} live={connected && m.worker.online !== false} />
      )}
      {!!task.task.prompt.trim() && (
        <DetailSection
          title="Task instructions"
          actions={
            <button
              type="button"
              className="bench-copy"
              onClick={() => onCopyText("Task instructions", task.task.prompt)}
            >
              <Copy size={12} />
              Copy
            </button>
          }
        >
          <Instructions prompt={task.task.prompt} />
        </DetailSection>
      )}
      <TaskRelatedResources related={related} />
      <Relations
        task={task}
        tree={hub.selectedTree}
        snapshotTasks={hub.tasks}
        snapshotTruncated={hub.snapshot?.tasksTruncated}
        onSelectTask={onSelect}
      />
      <DetailSection title="Routing">
        <dl className="bench-routing">
          {routing.map(([label, value]) => (
            <div key={label}>
              <dt>{label}</dt>
              <dd>{value || "—"}</dd>
            </div>
          ))}
        </dl>
      </DetailSection>
    </aside>
  );
}

function Instructions({ prompt }: { prompt: string }) {
  const content = useRef<HTMLDivElement>(null);
  const [expanded, setExpanded] = useState(false);
  const [long, setLong] = useState(false);
  useLayoutEffect(() => {
    const element = content.current;
    if (!element) return;
    const measure = () => setLong(element.scrollHeight > parseFloat(getComputedStyle(element).lineHeight) * 5 + 1);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [prompt]);
  return (
    <div className="bench-prompt">
      <div className={expanded ? undefined : "line-clamp-5 max-h-[5lh]"} onFocus={() => setExpanded(true)}>
        <div ref={content}>
          <MarkdownText markdown={prompt} />
        </div>
      </div>
      {long && (
        <button
          type="button"
          className="bench-copy"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? "Collapse" : "Show full prompt"}
        </button>
      )}
    </div>
  );
}
