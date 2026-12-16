import { describe, expect, it } from "vitest";

import { makeSnapshot } from "../test/fixtures";
import { partitionTopologyTasks } from "./topologyPartition";

describe("partitionTopologyTasks", () => {
  it("keeps active/blocked tasks and connected DAG islands on canvas while moving isolated terminal tasks to history", () => {
    const dispatched = makeSnapshot("t_live", { status: "running", updatedAtMs: 500 });
    const held = makeSnapshot("t_held", { status: "held", dependencies: [{ taskId: "t_fin_dep", condition: "finished" }], updatedAtMs: 400 });
    const finDep = makeSnapshot("t_fin_dep", { status: "finished", updatedAtMs: 300 });
    const parentFin = makeSnapshot("t_parent", { status: "finished", updatedAtMs: 250 });
    const childCan = makeSnapshot("t_child", { status: "cancelled", parentTaskId: "t_parent", updatedAtMs: 260 });

    const standaloneFinOld = makeSnapshot("t_s_fin_old", { status: "finished", updatedAtMs: 100 });
    const standaloneFinNew = makeSnapshot("t_s_fin_new", { status: "finished", updatedAtMs: 900 });
    const standaloneCan = makeSnapshot("t_s_can", { status: "cancelled", updatedAtMs: 700 });

    const result = partitionTopologyTasks([
      dispatched,
      held,
      finDep,
      parentFin,
      childCan,
      standaloneFinOld,
      standaloneFinNew,
      standaloneCan,
    ]);

    expect(result.canvasTasks.map((t) => t.id)).toEqual([
      "t_live",
      "t_held",
      "t_fin_dep",
      "t_parent",
      "t_child",
    ]);
    expect(result.standaloneFinished.map((t) => t.id)).toEqual(["t_s_fin_new", "t_s_fin_old"]);
    expect(result.standaloneCancelled.map((t) => t.id)).toEqual(["t_s_can"]);
  });

  it("keeps unfinished groups on canvas and files a standalone finished group as finished", () => {
    const pending = makeSnapshot("g_pending", { kind: "coordination", status: "pending" });
    const active = makeSnapshot("g_active", { kind: "coordination", status: "active" });
    const finished = makeSnapshot("g_finished", { kind: "coordination", status: "finished" });

    const result = partitionTopologyTasks([pending, active, finished]);

    expect(result.canvasTasks.map((t) => t.id)).toEqual(["g_pending", "g_active"]);
    expect(result.standaloneFinished.map((t) => t.id)).toEqual(["g_finished"]);
    expect(result.standaloneCancelled).toEqual([]);
  });

  it("handles an empty task list cleanly", () => {
    const result = partitionTopologyTasks([]);
    expect(result.canvasTasks).toEqual([]);
    expect(result.standaloneFinished).toEqual([]);
    expect(result.standaloneCancelled).toEqual([]);
  });
});

it("keeps an archived endpoint in History and includes every terminal task in By Worker", () => {
  const archived = makeSnapshot("archived", { status: "finished", archivedAtMs: 1 });
  const connected = makeSnapshot("connected", { status: "finished", dependencies: [{ taskId: "active", condition: "finished" }] });
  const active = makeSnapshot("active", { status: "queued", dependencies: [{ taskId: "archived", condition: "finished" }] });
  const tasks = [archived, connected, active];
  expect(partitionTopologyTasks(tasks).standaloneFinished).toEqual([archived]);
  expect(partitionTopologyTasks(tasks, "workers").canvasTasks).toEqual([active]);
});
