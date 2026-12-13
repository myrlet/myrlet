import type { RefObject } from "react";

import type { HubClient } from "../../api/client";
import type { TaskRecord } from "../../api/types";
import type { ActivityHint } from "../../state/useTaskActivity";
import { useActivityAutoRead } from "../../state/useActivityAutoRead";
import { useTaskActivity } from "../../state/useTaskActivity";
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

  return (
    <section className="task-activity-tab-pane raw-logs" aria-label="Activity">
      <ActivityTabView
        task={task}
        activity={activity}
        onCopyText={onCopyText}
      />
    </section>
  );
}
