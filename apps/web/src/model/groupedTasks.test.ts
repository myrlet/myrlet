// @vitest-environment node
import { expect, it } from "vitest";
import { makeSnapshot, makeWorker } from "../test/fixtures";
import { groupedTasks } from "./groupedTasks";
import { LIST_GROUPS } from "./workspaceMode";

it("keeps slot order, missing workers, released claims and unclaimed tasks distinct", () => {
  const workers = new Map([["w", makeWorker("w", { online: false, draining: true })]]);
  const tasks = [
    makeSnapshot("released", { status: "finished", claimedWorkerId: "w", slotId: "slot-1", claimReleasedAtMs: 5 }),
    makeSnapshot("ten", { status: "running", claimedWorkerId: "w", slotId: "slot-10" }),
    makeSnapshot("two", { status: "idle", claimedWorkerId: "w", slotId: "slot-2" }),
    makeSnapshot("missing", { status: "failed", claimedWorkerId: "unknown" }),
    makeSnapshot("waiting", { status: "queued", claimedWorkerId: null }),
  ];
  const { groups } = groupedTasks(tasks, "worker", workers);
  expect(groups.find(g => g.key === "w")?.rows.map(t => t.id)).toEqual(["two", "ten", "released"]);
  expect(groups.find(g => g.key === "unknown")?.rows).toEqual([tasks[3]]);
  expect(groups.at(-1)?.rows).toEqual([tasks[4]]);
});

it.each(LIST_GROUPS)("groups each unarchived task once by %s without mutating the snapshot", group => {
  expect(groupedTasks([], group, new Map()).order).toEqual([]);
  const tasks = Array.from({ length: 150 }, (_, i) => makeSnapshot(String(i), {
    role: i % 2 ? "backend" : null, status: i % 3 ? "running" : "failed", title: "长标题".repeat(90),
  }));
  const ids = tasks.map(t => t.id);
  const archived = makeSnapshot("archived", { status: "finished", archivedAtMs: 42 });
  const { order } = groupedTasks([...tasks, archived], group, new Map());
  expect(order).toHaveLength(tasks.length);
  expect(new Set(order)).toEqual(new Set(ids));
  expect(tasks.map(t => t.id)).toEqual(ids);
});
