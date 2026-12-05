/**
 * Task deliverables, parsed once per Task at the panel boundary.
 *
 * The Markdown link extractor pulls `unified` + `remark` + `mdast-util-to-string`.
 * Importing it eagerly put that parser stack in the initial bundle and parsing
 * the same Result in two child components. This hook is the single owner: it
 * loads the extractor on demand (a separate chunk) and hands the Outputs and
 * Related lists down to their presentational components.
 */

import { useEffect, useState } from "react";

import type { TaskRecord } from "../../api/types";
import type { TaskDeliverable } from "../../model/taskDeliverables";
import { hasResultMarkdown } from "../../model/taskResult";

interface DeliverablesState {
  readonly taskId: string;
  readonly outputs: readonly TaskDeliverable[];
  readonly related: readonly TaskDeliverable[];
}

export interface TaskDeliverablesState {
  readonly outputs: readonly TaskDeliverable[];
  readonly related: readonly TaskDeliverable[];
  /** The Task's Markdown and references have been parsed. */
  readonly loaded: boolean;
}

const EMPTY: readonly TaskDeliverable[] = [];

export function useTaskDeliverables(task: TaskRecord): TaskDeliverablesState {
  const [state, setState] = useState<DeliverablesState | null>(null);
  const resultMarkdown = task.deliverable.result?.markdown ?? null;
  const referenceKey = task.task.externalReferences.join("\u0000");
  const explicitLinkKey = task.deliverable.links.map((link) => link.id).join("\u0000");
  /* Nothing to parse: no Result, no explicit Deliverable Link, and no Task
     references. Answer synchronously and never load the extractor chunk. */
  const triviallyEmpty =
    !hasResultMarkdown(resultMarkdown) && referenceKey === "" && explicitLinkKey === "";

  useEffect(() => {
    if (triviallyEmpty) {
      setState({ taskId: task.id, outputs: EMPTY, related: EMPTY });
      return;
    }
    let cancelled = false;
    setState(null);
    void import("../../model/taskDeliverables")
      .then(({ taskDeliverables, isRelated }) => {
        if (cancelled) return;
        const all = taskDeliverables(task);
        setState({
          taskId: task.id,
          outputs: all.filter((item) => !isRelated(item)),
          related: all.filter(isRelated),
        });
      })
      .catch(() => {
        // A failed optional parse leaves the panel without deliverables rather
        // than breaking the Task surface.
        if (!cancelled) {
          setState({ taskId: task.id, outputs: EMPTY, related: EMPTY });
        }
      });
    return () => {
      cancelled = true;
    };
    // `task` identity changes on every detail refresh; the parsed inputs do not.
  }, [task.id, resultMarkdown, referenceKey, explicitLinkKey, triviallyEmpty]);

  if (triviallyEmpty) {
    return { outputs: EMPTY, related: EMPTY, loaded: true };
  }
  if (state === null || state.taskId !== task.id) {
    return { outputs: EMPTY, related: EMPTY, loaded: false };
  }
  return { outputs: state.outputs, related: state.related, loaded: true };
}
