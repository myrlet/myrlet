/**
 * Inline expandable Execution Details section inside the Unified Task Panel.
 *
 * Replaces the former modal Raw Logs dialog: expanding this section loads and
 * renders the complete `ActivityTabView` directly in the Task Panel's own
 * scroll container, preserving filters, search, pagination, and copy actions.
 */

import { useCallback, useEffect, useState } from "react";
import type { RefObject } from "react";
import { ChevronRight } from "lucide-react";

import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import type { TaskRecord } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import { useActivityAutoRead } from "../../state/useActivityAutoRead";
import { useTaskActivity } from "../../state/useTaskActivity";
import { archiveDownloadFilename, reportedError } from "./activityFacts";
import { ActivityTabView } from "./ActivityTabView";

export interface InlineExecutionDetailsProps {
  readonly task: TaskRecord;
  readonly clientRef: RefObject<HubClient | null>;
  readonly activityHint?: ActivityHint | null;
  readonly expanded: boolean;
  readonly onToggleExpanded: () => void;
  /** Render Activity directly inside a dedicated tab without the collapsible toggle bar. */
  readonly standalone?: boolean;
  readonly focusSeq?: number | null;
  readonly initialErrors?: boolean;
  readonly onOpenReport?: (markdown: string, recordedAtMs: number | null, source?: "summary") => void;
  readonly onCopyText: (label: string, text: string) => void;
  readonly triggerRef?: RefObject<HTMLButtonElement | null>;
  readonly sectionRef?: RefObject<HTMLElement | null>;
}

export function InlineExecutionDetails({
  task,
  clientRef,
  activityHint = null,
  expanded,
  onToggleExpanded,
  standalone = false,
  focusSeq = null,
  initialErrors = false,
  onOpenReport,
  onCopyText,
  triggerRef,
  sectionRef,
}: InlineExecutionDetailsProps) {
  const activity = useTaskActivity({ taskId: task.id, clientRef });
  useActivityAutoRead(activity, {
    taskId: task.id,
    activityCount: task.activityCount,
    active: expanded,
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
        setArchiveNotice(
          error instanceof Error ? error.message : "Failed to download the raw log archive.",
        );
      })
      .finally(() => {
        setArchiveDownloading(false);
      });
  }, [archiveDownloading, clientRef, task]);

  const loadedErrorCount = activity.items.filter(reportedError).length;
  const lastMessage = task.deliverable.summary?.trim() || null;
  const handleOpenLastMessage =
    lastMessage !== null && onOpenReport !== undefined
      ? () => onOpenReport(lastMessage, null, "summary")
      : undefined;

  if (standalone) {
    return (
      <section ref={sectionRef} className="task-activity-tab-pane raw-logs" aria-label="Activity">
        <ActivityTabView
          task={task}
          activity={activity}
          onCopyText={onCopyText}
          onDownloadArchive={handleDownloadArchive}
          onOpenLastMessage={handleOpenLastMessage}
          archiveDownloading={archiveDownloading}
          archiveNotice={archiveNotice}
          focusSeq={focusSeq}
          initialErrors={initialErrors}
          hideTelemetry
        />
      </section>
    );
  }

  return (
    <section
      ref={sectionRef}
      className="inline-exec-details"
      data-expanded={expanded ? "true" : undefined}
      aria-label="Execution details"
    >
      <button
        ref={triggerRef}
        type="button"
        className="inline-exec-details-toggle"
        aria-expanded={expanded}
        onClick={onToggleExpanded}
      >
        <ChevronRight size={14} className="inline-exec-chevron" aria-hidden="true" />
        <span className="inline-exec-title">Execution details</span>
        <span className="inline-exec-meta tabular">
          {task.activityCount} {task.activityCount === 1 ? "event" : "events"}
          {loadedErrorCount > 0 ? (
            <span className="inline-exec-errors"> · {loadedErrorCount} errors</span>
          ) : null}
        </span>
        <span className="inline-exec-action">{expanded ? "Collapse" : "Expand"}</span>
      </button>

      {expanded ? (
        <div className="inline-exec-details-body raw-logs">
          {task.deliverable.summary?.trim() ? (
            <details className="raw-logs-dialog-summary">
              <summary>Harness last message</summary>
              <p>{task.deliverable.summary}</p>
            </details>
          ) : null}
          <ActivityTabView
            task={task}
            activity={activity}
            onCopyText={onCopyText}
            onDownloadArchive={handleDownloadArchive}
            archiveDownloading={archiveDownloading}
            archiveNotice={archiveNotice}
            focusSeq={focusSeq}
            initialErrors={initialErrors}
            hideTelemetry
          />
        </div>
      ) : null}
    </section>
  );
}
