import { expect, it } from "vitest";
import { makeSnapshot } from "../test/fixtures";
import { buildTaskTreeRows } from "./taskTree";

it("sorts the displayed roots and siblings without separating children from their parent", () => {
  const old = makeSnapshot("old", { status: "finished", updatedAtMs: 1 });
  const live = makeSnapshot("live", { status: "dispatched", updatedAtMs: 2 });
  const parent = { parentTaskId: live.id, rootTaskId: live.id, depth: 1 };
  const children = [
    makeSnapshot("ended-child", { ...parent, status: "finished", updatedAtMs: 3 }),
    makeSnapshot("running-child", { ...parent, status: "dispatched", updatedAtMs: 4 }),
  ];
  const tasks = [old, ...children, live];
  const expanded = new Set([live.id]);
  const byStatus = buildTaskTreeRows(tasks, expanded, {}, { key: "status", direction: "asc" });
  expect(byStatus.map(row => row.id)).toEqual(["live", "running-child", "ended-child", "old"]);
  const byAge = buildTaskTreeRows(tasks, expanded, {}, { key: "updated", direction: "asc" });
  expect(byAge.map(row => row.id)).toEqual(["old", "live", "ended-child", "running-child"]);
});
