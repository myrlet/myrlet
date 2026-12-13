import { useEffect, useRef, useState, type RefObject } from "react";
import { Braces, Clipboard, Copy, Download, FileText } from "lucide-react";
import type { TaskRecord } from "../../api/types";
import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import { DetailActionMenu } from "../../shared/ui/DetailActionMenu";
import { MenuItem } from "../../shared/ui/DropdownMenu";
import { TaskSheet } from "./TaskSheet";
import { JsonViewer } from "../../shared/ui/JsonViewer";
import { hasResult } from "../../model/taskResult";
import { archiveDownloadFilename } from "./activityFacts";
import { MarkdownText } from "./MarkdownText";

export function TaskActions({
  task,
  archiveRevision,
  clientRef,
  onCopyText,
}: {
  task: TaskRecord;
  archiveRevision: number;
  clientRef: RefObject<HubClient | null>;
  onCopyText: (label: string, value: string) => void;
}) {
  const [sheet, setSheet] = useState<"json" | "summary" | "error" | null>(null);
  const [failure, setFailure] = useState<{ revision: number; missing: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);
  const close = () => setSheet(null);
  const download = async () => {
    const client = clientRef.current;
    if (!client || busy) return;
    const controller = new AbortController();
    request.current = controller;
    setBusy(true);
    try {
      const blob = await client.getTaskArchive(task.id, controller.signal);
      if (controller.signal.aborted || client !== clientRef.current) return;
      const anchor = document.createElement("a");
      anchor.href = URL.createObjectURL(blob);
      anchor.download = archiveDownloadFilename(task);
      document.body.appendChild(anchor);
      anchor.click();
      close();
      anchor.remove();
      URL.revokeObjectURL(anchor.href);
    } catch (cause) {
      if (controller.signal.aborted || client !== clientRef.current) return;
      setFailure({ revision: archiveRevision, missing: cause instanceof HubApiError && cause.status === 404 });
      setSheet("error");
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  };
  return (
    <>
      <DetailActionMenu label="Task actions">
        <MenuItem
          className="activity-overflow-item"
          onClick={() => onCopyText("Task JSON", JSON.stringify(task, null, 2))}
        >
          <Clipboard size={14} />
          Copy raw JSON
        </MenuItem>
        <MenuItem className="activity-overflow-item" onClick={() => setSheet("json")}>
          <Braces size={14} />
          Inspect raw JSON
        </MenuItem>
        <MenuItem className="activity-overflow-item" onClick={() => onCopyText("Task ID", task.id)}>
          <Copy size={14} />
          Copy Task ID
        </MenuItem>
        {hasResult(task) && task.deliverable.summary?.trim() && (
          <MenuItem className="activity-overflow-item" onClick={() => setSheet("summary")}>
            <FileText size={14} />
            Harness summary
          </MenuItem>
        )}
        {task.kind === "execution" && (
          <MenuItem className="activity-overflow-item" disabled={busy || !clientRef.current} onClick={download}>
            <Download size={14} />
            {busy ? "Downloading…" : "Download archive"}
          </MenuItem>
        )}
      </DetailActionMenu>
      {sheet === "json" && (
        <TaskSheet title="Raw JSON" close={close}>
          <JsonViewer value={task} label="Task JSON" onCopyText={onCopyText} />
        </TaskSheet>
      )}
      {sheet === "summary" && (
        <TaskSheet
          title="Harness summary"
          close={close}
          actions={
            <button
              className="bench-copy"
              onClick={() => onCopyText("Harness summary", task.deliverable.summary ?? "")}
            >
              <Copy size={13} />
              Copy
            </button>
          }
        >
          <MarkdownText markdown={task.deliverable.summary ?? ""} />
        </TaskSheet>
      )}
      {sheet === "error" && (
        <TaskSheet title="Download archive" close={close}>
          {failure?.missing && failure.revision !== archiveRevision ? (
            <p role="status">The archive changed. Try the download again.</p>
          ) : (
            <p role="alert">{failure?.missing ? "The raw log archive is not available yet." : "Could not download the archive."}</p>
          )}
          <button className="bench-copy" disabled={busy} onClick={download}>Retry download</button>
        </TaskSheet>
      )}
    </>
  );
}
