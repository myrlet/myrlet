import { useMemo, useState } from "react";
import { MarkdownText } from "./MarkdownText";
import { formatDuration } from "../../format";
import { ChevronDown, Copy, FileText } from "lucide-react";
import type { TaskRecord } from "../../api/types";
import { cancelAnswer } from "../../model/taskPresentation";
import { useTaskPresentation } from "../../state/TaskCardFacts";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { TaskSheet } from "./TaskSheet";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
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
  const [promptOpen, setPromptOpen] = useState(false);
  const worker = m.worker.kind === "preferred" ? `Pref ${m.worker.label}` : m.worker.label;
  const routing = [
    ["Model", task.run?.model ?? task.task.execution?.preferredModel],
    ["Timeout", m.timeout],
    ["Capabilities", m.requiredCapabilities.join(", ")],
  ].filter(([, value]) => value);
  return (
    <aside className="bench-context min-w-0 overflow-y-auto bg-canvas" aria-label="Task context">
      <header>
        <h2>{m.title}</h2>
        <div className="bench-facts" title={m.relativeTime}>
          <span className="task-dot" data-status={m.statusTone} data-kind={m.kind} />
          {m.statusLabel}
          {m.worker.kind === "assigned" && <span className="truncate">· {worker}</span>}
          {duration && <span>· {duration}</span>}
          {m.archived && <span>Archived</span>}
        </div>
      </header>
      <div className="context-rows">
        {m.worker.kind !== "none" && (
          <div className="context-row">
            <span>Worker</span>
            <span className="truncate" title={m.worker.title}>
              {worker}
            </span>
          </div>
        )}
        {executor && m.executorKind && (
          <div className="context-row">
            <span>Harness</span>
            <span className="inline-flex items-center gap-1">
              <HarnessGlyph kind={m.executorKind} />
              {executor}
            </span>
          </div>
        )}
        {task.kind === "execution" && !!task.progress?.length && (
          <PlanSection steps={task.progress} status={task.status} live={connected && m.worker.online !== false} />
        )}
        <div className="context-row">
          <span>Task ID</span>
          <button
            className="bench-copy mono"
            type="button"
            aria-label="Copy Task ID"
            title={task.id}
            onClick={() => onCopyText("Task ID", task.id)}
          >
            #{task.id.slice(-6)} <Copy size={12} />
          </button>
        </div>
      </div>
      {!!task.task.prompt.trim() && (
        <button className="bench-copy" onClick={() => setPromptOpen(true)}>
          <FileText size={14} />
          View prompt
        </button>
      )}
      {promptOpen && (
        <TaskSheet
          title="Task instructions"
          close={() => setPromptOpen(false)}
          actions={
            <button className="bench-copy" onClick={() => onCopyText("Task instructions", task.task.prompt)}>
              <Copy size={13} />
              Copy
            </button>
          }
        >
          <MarkdownText markdown={task.task.prompt} />
        </TaskSheet>
      )}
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
      <TaskRelatedResources related={related} />
      <Relations
        task={task}
        tree={hub.selectedTree}
        snapshotTasks={hub.selectedTree?.childSummaries ? [...hub.tasks, ...hub.selectedTree.childSummaries] : hub.tasks}
        snapshotTruncated={hub.snapshot?.tasksTruncated}
        onSelectTask={onSelect}
      />
      {!!routing.length && (
        <details className="context-routing">
          <summary>
            Routing <ChevronDown size={13} />
          </summary>
          <dl>
            {routing.map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd>{value}</dd>
              </div>
            ))}
          </dl>
        </details>
      )}
    </aside>
  );
}
