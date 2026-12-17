import { Copy } from "lucide-react";
import type { TaskRecord } from "../../api/types";
import { DetailSection } from "./DetailSection";
import { MarkdownText } from "./MarkdownText";

export function hasTaskInstructions({ task }: TaskRecord) {
  return [task.prompt.trim(), task.input, task.expectedOutput].some(value => value != null && value !== "");
}

export function TaskInstructions({ task, onCopyText }: {
  task: TaskRecord;
  onCopyText: (label: string, text: string) => void;
}) {
  const { prompt, expectedOutput, input } = task.task;
  const data = [["Expected output", expectedOutput], ["Input", input]] as const;
  return (
    <div className="task-instructions">
      {task.status === "draft" && !prompt.trim() && (
        <p className="text-muted" role="status">A prompt is needed before this draft can run.</p>
      )}
      {!!prompt.trim() && (
        <DetailSection title="Prompt" label="Task instructions" actions={
          <button type="button" className="bench-copy" onClick={() => onCopyText("Task instructions", prompt)}>
            <Copy size={13} aria-hidden /> Copy
          </button>
        }>
          <MarkdownText markdown={prompt} />
        </DetailSection>
      )}
      {data.map(([label, value]) => value != null && value !== "" && (
        <DetailSection key={label} title={label}>
          <pre className="instruction-data">{typeof value === "string" ? value : JSON.stringify(value, null, 2)}</pre>
        </DetailSection>
      ))}
    </div>
  );
}
