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
import { TaskRelatedResources } from "./ResultAndArtifacts";
import { useTaskDeliverables } from "./useTaskDeliverables";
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
  const { related } = useTaskDeliverables(task);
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
        <CapabilityDiagnostic required={m.requiredCapabilities} workers={hub.workers} onInspect={onInspectWorkers} />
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
      {task.run?.endOutcome && task.run.endOutcome !== "completed" && <p>Last Harness turn {task.run.endOutcome}</p>}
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
          <div className="bench-prompt">{task.task.prompt}</div>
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
