import { useCallback, useEffect, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import type { TaskRecord } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import { useActivityAutoRead } from "../../state/useActivityAutoRead";
import { useTaskActivity } from "../../state/useTaskActivity";
import { archiveDownloadFilename } from "./activityFacts";
import { ActivityTabView } from "./ActivityTabView";

export interface InlineExecutionDetailsProps {
  readonly task: TaskRecord;
  readonly clientRef: RefObject<HubClient | null>;
  readonly activityHint?: ActivityHint | null;
  readonly onCopyText: (label: string, text: string) => void;
}

export function InlineExecutionDetails({
  task,
  clientRef,
  activityHint = null,
  onCopyText,
}: InlineExecutionDetailsProps) {
  const activity = useTaskActivity({ taskId: task.id, clientRef });
  useActivityAutoRead(activity, {
    taskId: task.id,
    activityCount: task.activityCount,
    active: true,
    hint: activityHint,
  });

  const [archiveDownloading, setArchiveDownloading] = useState(false);
  const [archiveNotice, setArchiveNotice] = useState<string | null>(null);

  useEffect(() => {
    setArchiveDownloading(false);
    setArchiveNotice(null);
  }, [task.id]);

  const handleDownloadArchive = useCallback(() => {
    const client = clientRef.current;
    if (client === null || archiveDownloading) return;
    setArchiveDownloading(true);
    setArchiveNotice(null);
    void client
      .getTaskArchive(task.id)
      .then((blob) => {
        const url = URL.createObjectURL(blob);
        const anchor = document.createElement("a");
        anchor.href = url;
        anchor.download = archiveDownloadFilename(task);
        document.body.appendChild(anchor);
        anchor.click();
        anchor.remove();
        URL.revokeObjectURL(url);
      })
      .catch((error: unknown) => {
        if (error instanceof HubApiError && error.status === 404) {
          setArchiveNotice("No raw log archive is available (not uploaded yet or expired).");
          return;
        }
        setArchiveNotice(error instanceof Error ? error.message : "Failed to download the raw log archive.");
      })
      .finally(() => {
        setArchiveDownloading(false);
      });
  }, [archiveDownloading, clientRef, task]);

  return (
    <section className="task-activity-tab-pane raw-logs" aria-label="Activity">
      <ActivityTabView
        task={task}
        activity={activity}
        onCopyText={onCopyText}
        onDownloadArchive={handleDownloadArchive}
        archiveDownloading={archiveDownloading}
        archiveNotice={archiveNotice}
        hideTelemetry
      />
    </section>
  );
}
