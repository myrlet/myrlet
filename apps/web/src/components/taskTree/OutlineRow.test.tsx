/**
 * UI-05: the List row's "unfinished" pill counts descendants, not the row
 * itself. A queued parent with one queued child has one unfinished child, even
 * though its subtree summary says two.
 */

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { TreeRow } from "../../model/taskTree";
import { makeSnapshot } from "../../test/fixtures";
import { OutlineRow } from "./OutlineRow";

afterEach(cleanup);

function queuedParentWithOneChild(): TreeRow {
  const task = makeSnapshot("task-parent", {
    status: "queued",
    title: "Parent",
    subtree: { total: 2, held: 0, queued: 2, dispatched: 0, finished: 0, cancelled: 0 },
  });
  return {
    task,
    id: task.id,
    parentTaskId: null,
    title: task.title,
    status: "queued",
    depth: 0,
    hasChildren: true,
    childCount: 1,
    expanded: true,
    matchesFilter: true,
    isLastSibling: true,
    ancestorContinuations: [],
    dependencyCount: 0,
    hasSourceTask: false,
  };
}

describe("OutlineRow subtree summary", () => {
  it("reports one unfinished child, excluding the row itself", () => {
    const { container } = render(
      <OutlineRow
        row={queuedParentWithOneChild()}
        selected={false}
        workerById={new Map()}
        onSelectTask={() => undefined}
        onToggleExpand={() => undefined}
        onCopyId={() => undefined}
        compact={false}
      />,
    );

    const pill = container.querySelector('[data-child-summary="true"]');
    expect(pill?.textContent?.replace(/\s+/g, " ").trim()).toBe("1 子任务 · 1 未结束");
  });
});
