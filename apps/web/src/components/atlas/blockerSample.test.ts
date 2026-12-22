import { expect, it } from "vitest";
import { buildTaskRelationIndex } from "../../model/taskRelations";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { makeSnapshot } from "../../test/fixtures";
import { mixedPreview, sample } from "./blockerSample";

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
