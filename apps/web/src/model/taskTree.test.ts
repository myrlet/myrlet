/**
 * Pure Task Tree projection: sibling order, ancestor continuation stems, and
 * filter matches that keep their ancestor chain.
 */

import { describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../api/types";
import { makeSnapshot, makeTaskRecord, type SnapshotOverrides } from "../test/fixtures";
import { buildTaskTreeRows, taskTitle } from "./taskTree";

function summary(overrides: SnapshotOverrides & { id: string }): SnapshotTaskSummary {
  return makeSnapshot(overrides.id, {
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_000,
    ...overrides,
  });
}

describe("buildTaskTreeRows", () => {
  it("orders siblings by createdAtMs then id, and keeps collapsed children off the outline", () => {
    const rows = buildTaskTreeRows(
      [
        summary({ id: "later", createdAtMs: 2 }),
        summary({ id: "b", createdAtMs: 1 }),
        summary({ id: "a", createdAtMs: 1 }),
        summary({ id: "child", parentTaskId: "a", depth: 2, createdAtMs: 3 }),
      ],
      new Set(),
    );

    expect(rows.map((row) => row.id)).toEqual(["a", "b", "later"]);
    expect(rows.find((row) => row.id === "a")?.hasChildren).toBe(true);
    expect(rows.find((row) => row.id === "a")?.expanded).toBe(false);
  });

  it("draws ancestor continuation stems only for siblings that still follow", () => {
    const rows = buildTaskTreeRows(
      [
        summary({ id: "root" }),
        summary({ id: "c1", parentTaskId: "root", depth: 2 }),
        summary({ id: "c2", parentTaskId: "root", depth: 2 }),
        summary({ id: "g1", parentTaskId: "c1", depth: 3 }),
      ],
      new Set(["root", "c1"]),
    );

    const byId = new Map(rows.map((row) => [row.id, row]));
    expect(rows.map((row) => row.id)).toEqual(["root", "c1", "g1", "c2"]);
    expect(byId.get("c1")?.isLastSibling).toBe(false);
    expect(byId.get("c2")?.isLastSibling).toBe(true);
    expect(byId.get("g1")?.ancestorContinuations).toEqual([true]);
    expect(byId.get("g1")?.isLastSibling).toBe(true);
  });

  it("keeps a matching child's non-matching ancestors at their real depth", () => {
    const tasks = [
      summary({ id: "root", status: "finished" }),
      summary({ id: "child", parentTaskId: "root", depth: 2, status: "queued" }),
      summary({ id: "other", status: "finished" }),
    ];

    const rows = buildTaskTreeRows(tasks, new Set(), { statuses: new Set(["queued"]) });
    expect(rows.map((row) => [row.id, row.depth, row.matchesFilter])).toEqual([
      ["root", 0, false],
      ["child", 1, true],
    ]);
  });

  it("keeps an ancestor outside the Active perspective so the child is not a root", () => {
    const tasks = [
      summary({ id: "root", status: "finished" }),
      summary({ id: "child", parentTaskId: "root", depth: 2, status: "dispatched" }),
    ];

    const rows = buildTaskTreeRows(tasks, new Set(), { perspective: "active" });
    expect(rows.map((row) => [row.id, row.depth])).toEqual([
      ["root", 0],
      ["child", 1],
    ]);
  });

  it("never lets a status filter select a group, whose finished differs from an execution's", () => {
    const tasks = [
      summary({ id: "group", kind: "coordination", status: "finished" }),
      summary({ id: "done", parentTaskId: "group", depth: 2, status: "finished" }),
      summary({ id: "lone", kind: "coordination", status: "finished" }),
    ];

    const rows = buildTaskTreeRows(tasks, new Set(), { statuses: new Set(["finished"]) });
    expect(rows.map((row) => [row.id, row.kind, row.status, row.matchesFilter])).toEqual([
      ["group", "coordination", "finished", false],
      ["done", "execution", "finished", true],
    ]);
  });

  it("keeps an unfinished group in the Active perspective and drops a finished one", () => {
    const tasks = [
      summary({ id: "pending", kind: "coordination", status: "pending", createdAtMs: 1 }),
      summary({ id: "active", kind: "coordination", status: "active", createdAtMs: 2 }),
      summary({ id: "ended", kind: "coordination", status: "finished", createdAtMs: 3 }),
    ];

    const rows = buildTaskTreeRows(tasks, new Set(), { perspective: "active" });
    expect(rows.map((row) => row.id)).toEqual(["pending", "active"]);
  });

  it("reads the title through either wire shape", () => {
    const record = makeTaskRecord("r", { task: { ...makeTaskRecord("r").task, title: "Record title" } });
    expect(taskTitle(record)).toBe("Record title");
    expect(taskTitle(summary({ id: "s", title: "Summary title" }))).toBe("Summary title");
  });
});
