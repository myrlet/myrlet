// @vitest-environment node

import { expect, it } from "vitest";
import type { InboxTaskSummary } from "../../api/types";
import { buildTaskRelationIndex } from "../../model/taskRelations";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { makeSnapshot } from "../../test/fixtures";
import {
  hiddenPendingBlockerCount,
  mixedPreview,
  sample,
} from "./blockerSample";

it("exposes the hidden dependency state without dropping any rows", () => {
  const rows = ["running", "running", "held"].map((status, id) => ({status, id}));
  expect(sample(rows, 2).map(r => r.id)).toEqual([0,2,1]);
  expect(rows.map(r => r.id)).toEqual([0,1,2]);
  expect(sample(rows, 4)).toBe(rows);
});
it("keeps original order for uniform states and for the selected rows", () => {
  const rows = ["held", "held", "held", "running", "running"].map((status, id) => ({status,id}));
  expect(sample(rows.slice(0,3),2)).toEqual(rows.slice(0,3));
  expect(sample(rows,4).map(r => r.id)).toEqual([0,1,2,3,4]);
});
it("fills missing states from the original order without mutating the dependency list", () => {
  const rows = [
    { status: undefined, id: 0 },
    { status: undefined, id: 1 },
    { status: "held", id: 2 },
    { status: "running", id: 3 },
  ];
  expect(sample(rows, 2).map(row => row.id)).toEqual([0, 2, 1, 3]);
  expect(rows.map(row => row.id)).toEqual([0, 1, 2, 3]);
});
it("keeps the held signal's accessible text aligned with the two visible blockers", () => {
  const tasks = [
    makeSnapshot("held", {
      status: "held",
      title: "Waiting on build",
      dependencies: [
        { taskId: "running", condition: "finished" },
        { taskId: "waiting", condition: "finished" },
      ],
      blockedBy: [
        { taskId: "running", condition: "finished", status: "running" },
        { taskId: "waiting", condition: "finished", status: "held" },
      ],
    }),
    makeSnapshot("running", { status: "running", title: "Build" }),
    makeSnapshot("waiting", { status: "held", title: "Review" }),
  ];
  const graph = buildTaskRelationIndex(tasks);
  const base = selectTaskPresentation(tasks[0], { graph });
  const preview = mixedPreview(base, 1);
  expect(preview.blockers[0].title).toBe("Build");
  expect(preview.signal.ariaText).toContain("Build (Running)");
  expect(preview.signal.ariaText).not.toContain("Review");
  expect(base.blockers[0].title).toBe("Build");
  expect(base.signal.ariaText).toContain("Blocked by 2 tasks");
});

function inboxSummary(entries: Readonly<Record<string, number>>): ReadonlyMap<string, InboxTaskSummary> {
  return new Map(Object.entries(entries).map(([taskId, pendingDecisionCount]) => [
    taskId,
    { taskId, pendingDecisionCount, unreadNoticeCount: 0 },
  ]));
}

function heldPresentation(blockedBy: readonly {
  taskId: string;
  condition: "finished";
  status: "running" | "held" | "queued";
}[]) {
  const task = makeSnapshot("held", { status: "held", title: "Waiting on upstream", blockedBy: [...blockedBy] });
  return selectTaskPresentation(task, { graph: buildTaskRelationIndex([task]) });
}

it("counts a hidden same-status blocker with pending decisions without changing sampling", () => {
  const base = heldPresentation([
    { taskId: "visible", condition: "finished", status: "held" },
    { taskId: "hidden", condition: "finished", status: "held" },
  ]);
  const summary = inboxSummary({ hidden: 1 });
  const preview = mixedPreview(base, 1, summary);
  expect(preview.blockers.map(row => row.id)).toEqual(sample(base.blockers, 1).map(row => row.id));
  expect(preview.blockers[0].id).toBe("visible");
  expect(hiddenPendingBlockerCount(preview.blockers, 1, summary)).toBe(1);
  expect(preview.signal.ariaText).toContain("1 hidden upstream task has pending decisions in Inbox");
});

it("does not count pending decisions on an already visible blocker", () => {
  const base = heldPresentation([
    { taskId: "visible", condition: "finished", status: "running" },
    { taskId: "hidden", condition: "finished", status: "held" },
  ]);
  const summary = inboxSummary({ visible: 2 });
  const preview = mixedPreview(base, 1, summary);
  expect(hiddenPendingBlockerCount(preview.blockers, 1, summary)).toBe(0);
  expect(preview.signal.ariaText).not.toContain("hidden upstream");
});

it("does not treat an unknown hidden summary as pending", () => {
  const base = heldPresentation([
    { taskId: "visible", condition: "finished", status: "running" },
    { taskId: "hidden", condition: "finished", status: "held" },
  ]);
  const unknown = new Map<string, InboxTaskSummary>([
    ["hidden", { taskId: "hidden", pendingDecisionCount: Number.NaN, unreadNoticeCount: 0 }],
  ]);
  expect(hiddenPendingBlockerCount(base.blockers, 1)).toBe(0);
  expect(hiddenPendingBlockerCount(base.blockers, 1, new Map())).toBe(0);
  expect(hiddenPendingBlockerCount(base.blockers, 1, unknown)).toBe(0);
  expect(mixedPreview(base, 1, unknown).signal.ariaText).not.toContain("hidden upstream");
});

it("counts hidden tasks with pending decisions rather than their decision counts", () => {
  const base = heldPresentation([
    { taskId: "visible", condition: "finished", status: "running" },
    { taskId: "hidden-a", condition: "finished", status: "held" },
    { taskId: "hidden-b", condition: "finished", status: "queued" },
  ]);
  const summary = inboxSummary({ "hidden-a": 4, "hidden-b": 2 });
  const preview = mixedPreview(base, 1, summary);
  expect(hiddenPendingBlockerCount(preview.blockers, 1, summary)).toBe(2);
  expect(preview.signal.ariaText).toContain("2 hidden upstream tasks have pending decisions in Inbox");
  expect(preview.signal.ariaText).not.toContain("6 hidden");
  expect(hiddenPendingBlockerCount(preview.blockers, 1, inboxSummary({ "hidden-a": 3 }))).toBe(1);
});
