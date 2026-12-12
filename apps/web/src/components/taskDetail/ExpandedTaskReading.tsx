import { useRef } from "react";
import type { RefObject } from "react";
import type { HubClient } from "../../api/client";
import type { TaskRecord } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import { InlineExecutionDetails } from "./InlineExecutionDetails";
import { JsonViewer } from "./JsonViewer";
import { ResultAndArtifacts } from "./ResultAndArtifacts";
import { useTaskDeliverables } from "./useTaskDeliverables";

const modes = ["Activity", "Result & Artifacts", "JSON"] as const;
export type ReadingMode = typeof modes[number];

export function ExpandedTaskReading({ task, clientRef, activityHint, mode, onMode, onOpenReport, onCopyText }: {
  readonly task: TaskRecord;
  readonly clientRef: RefObject<HubClient | null>;
  readonly activityHint?: ActivityHint | null;
  readonly mode: ReadingMode;
  readonly onMode: (mode: ReadingMode) => void;
  readonly onOpenReport: (text: string, recordedAtMs: number | null, source?: "summary") => void;
  readonly onCopyText: (label: string, text: string) => void;
}) {
  const tabs = useRef<HTMLDivElement>(null);
  const { outputs } = useTaskDeliverables(task);
  return <section className="workbench-reading" aria-label="Task reading pane">
    <div className="task-detail-tabs" role="tablist" aria-label="Workbench views" ref={tabs} onKeyDown={event => {
      const index = modes.indexOf(mode);
      const next = { Home: 0, End: 2, ArrowLeft: (index + 2) % 3, ArrowRight: (index + 1) % 3 }[event.key];
      if (next === undefined) return;
      event.preventDefault();
      onMode(modes[next]);
      tabs.current?.querySelectorAll('button')[next]?.focus();
    }}>
      {modes.map(item => <button key={item} type="button" role="tab" className="task-detail-tab"
        data-active={mode === item || undefined} aria-selected={mode === item} tabIndex={mode === item ? 0 : -1}
        onClick={() => onMode(item)}>{item}</button>)}
    </div>
    <div className="workbench-reading-body" role="tabpanel" aria-label={mode} key={mode}>
      <div className="workbench-reading-content">
        {mode === "Activity" && <InlineExecutionDetails task={task} clientRef={clientRef} activityHint={activityHint}
          expanded standalone onToggleExpanded={() => {}} onOpenReport={onOpenReport} onCopyText={onCopyText} />}
        {mode === "Result & Artifacts" && <ResultAndArtifacts key={task.id} initiallyExpanded={task.status === "finished"} task={task} outputs={outputs} clientRef={clientRef}
          onOpenReport={onOpenReport} onCopyText={onCopyText} emptyFallback={<p className="reading-empty" role="status">No result or artifacts yet.</p>} />}
        {mode === "JSON" && <JsonViewer value={task} onCopyText={onCopyText} />}
      </div>
    </div>
  </section>;
}
