/**
 * Task deliverables derived synchronously from explicit `deliverable.links`
 * (outputs) and `task.externalReferences` (related).
 */

import { useMemo } from "react";

import type { TaskRecord } from "../../api/types";
import { isRelated, taskDeliverables } from "../../model/taskDeliverables";
import type { TaskDeliverable } from "../../model/taskDeliverables";

export interface TaskDeliverablesState {
  readonly outputs: readonly TaskDeliverable[];
  readonly related: readonly TaskDeliverable[];
}

export function useTaskDeliverables(task: TaskRecord): TaskDeliverablesState {
  return useMemo(() => {
    const all = taskDeliverables(task);
    return {
      outputs: all.filter((item) => !isRelated(item)),
      related: all.filter(isRelated),
    };
  }, [task]);
}
