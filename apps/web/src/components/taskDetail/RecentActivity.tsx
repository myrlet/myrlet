/**
 * Compact recent Activity for a dispatched Task's Overview.
 *
 * The full timeline stays behind the Activity tab. This section reads only the
 * tail window the Hub already counts (`activityCount`), renders the last few
 * readable items, and offers one explicit way into the full timeline. It never
 * pages the whole history, never polls, and never infers an event the Hub did
 * not report. The Activity tab keeps its own filter, expansion, and scroll
 * state, so opening it from here resumes that reading context.
 */

import { useEffect, useState } from "react";
import type { RefObject } from "react";
import { Activity } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { ActivityItem, TaskRecord } from "../../api/types";
import { isOmitted } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import { DetailSection } from "./DetailSection";
import { QuietLink } from "./QuietLink";
import {
  activityIcon,
  activityLabel,
  activityPreview,
  reasoningSummary,
  reasoningText,
} from "./activityFacts";

/** Bound the preview to a single small page. */
const TAIL_WINDOW = 12;
const MAX_ROWS = 3;

/** Drop lifecycle boundaries and empty reasoning steps from the compact feed. */
function isReadable(item: ActivityItem): boolean {
  if (item.kind === "lifecycle") return false;
  if (item.kind === "reasoning" && !isOmitted(item.data)) {
    return reasoningSummary(item.data) !== null || reasoningText(item.data) !== null;
  }
  return true;
}

export function RecentActivity({
  task,
  clientRef,
  activityHint,
  onOpenActivity,
}: {
  readonly task: TaskRecord;
  readonly clientRef: RefObject<HubClient | null>;
  readonly activityHint?: ActivityHint | null;
  readonly onOpenActivity: () => void;
}) {
  const [items, setItems] = useState<readonly ActivityItem[]>([]);
  const revision = activityHint?.taskId === task.id || activityHint?.taskId === null ? activityHint.revision : 0;
  useEffect(() => {
    const client = clientRef.current;
    if (!client || task.activityCount <= 0) return;
    const controller = new AbortController();
    // The count is a lower bound for the last sequence, not a cursor. Never
    // label a truncated page as the most recent events if sequences have gaps.
    const after = task.activityCount > TAIL_WINDOW ? task.activityCount - TAIL_WINDOW - 1 : null;
    void client.getTaskActivity(task.id, after, TAIL_WINDOW, controller.signal).then(page => {
      if (!controller.signal.aborted && clientRef.current === client) {
        setItems(page.truncated ? [] : page.items.filter(isReadable).slice(-MAX_ROWS));
      }
    }).catch(() => {
      if (!controller.signal.aborted) setItems([]);
    });
    return () => controller.abort();
  }, [clientRef, revision, task.activityCount, task.id]);

  if (!items.length) return null;
  return <DetailSection title="Recent activity" actions={
    <QuietLink icon={Activity} title="Open the full Activity timeline" onClick={onOpenActivity}>Open Activity</QuietLink>
  }>
    <ul className="recent-activity-list">
      {items.map(item => {
        const Icon = activityIcon(item);
        return <li key={item.seq}>
          <Icon size={13} aria-hidden="true" />
          <span>{activityLabel(item)}</span>
          <span className="truncate">{activityPreview(item)}</span>
        </li>;
      })}
    </ul>
  </DetailSection>;
}
