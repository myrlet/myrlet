// @vitest-environment node

/** Pure edge cases of the Task status signal and presentation selector. */

import { describe, expect, it } from "vitest";

import { emptyRoundStats, makeSnapshot, makeTaskRecord, makeWorker } from "../test/fixtures";
import { buildTaskRelationIndex, relatedTaskIds } from "./taskRelations";
import { selectTaskPresentation } from "./taskPresentation";

describe("Task status signal edge cases", () => {
  it("keeps an unrecognized status readable without inventing a lifecycle state", () => {
    const task = makeSnapshot("future", { status: "paused" as never });
    expect(selectTaskPresentation(task)).toMatchObject({
      id: task.id, status: "paused", statusLabel: "Unknown", stateFacts: null,
      signal: { text: "Unknown status" },
    });
    const held = makeSnapshot("waiting", {
      status: "held", blockedBy: [{ taskId: task.id, status: task.status, condition: "finished" }],
    });
    expect(selectTaskPresentation(held).signal.ariaText).toContain("(Unknown)");
  });

  it("keeps a sparse claim distinct from an offline Worker or a valid archive stamp", () => {
    const task = makeSnapshot("partial", {
      status: "starting", claimedWorkerId: "unloaded", priority: undefined, archivedAtMs: NaN,
    });
    expect(selectTaskPresentation(task)).toMatchObject({
      priority: "normal", handle: null, archived: false, usage: null, roundNumber: null,
      worker: { kind: "assigned", workerId: "unloaded", online: null, osFamily: null },
    });
  });

  it("describes finished work with the recorded end time and settled Rounds only", () => {
    const task = makeSnapshot("t_finished", {
      status: "finished",
      createdAtMs: 1_000,
      finishedAtMs: 61_000,
      rounds: emptyRoundStats({ observed: 1, settled: 1, knownSteps: 2, completedSteps: 2 }),
    });
    const presentation = selectTaskPresentation(task);
    expect(presentation.signal).toMatchObject({
      text: "1 round · 2/2 steps · 1m",
      tone: "finished",
    });
    expect(presentation.duration).toBe("1m");

    const bare = selectTaskPresentation(makeSnapshot("t_bare", { status: "finished" }));
    expect(bare.signal.text).toBe("End time not recorded");
  });

  it("keeps failed duration honest and never turns a missing end stamp into elapsed", () => {
    const failed = makeSnapshot("t_failed", { status: "failed", createdAtMs: 1_000, finishedAtMs: 9_000 });
    expect(selectTaskPresentation(failed).signal.text).toBe("Failed · 8s");
    expect(selectTaskPresentation(makeSnapshot("t_failed_bare", { status: "failed" })).signal.text).toBe("Failed");
  });

  it("names a cancelled Task's noteworthy answer, protected claim and elapsed time", () => {
    const task = makeSnapshot("t_cancel", {
      status: "cancelled",
      claimedWorkerId: "w",
      claimReleasedAtMs: null,
      cancelState: "failed",
      createdAtMs: 1_000,
      finishedAtMs: 5_000,
    });
    const presentation = selectTaskPresentation(task);
    expect(presentation.signal.text).toBe("Cancel failed · Claim protected until safe release · 4s");
    expect(presentation.signal.ariaText).toBe("Cancel failed · Claim protected until safe release · 4s");
    expect(presentation.signal.tone).toBe("cancel");
  });

  it("uses the recorded claim time for elapsed time only while live", () => {
    const running = makeTaskRecord("t_elapsed", { status: "running", claimedAtMs: 10_000, updatedAtMs: 10_000 });
    expect(selectTaskPresentation(running, { nowMs: 70_000 }).elapsed).toBe("1m");
    const finished = makeTaskRecord("t_elapsed_done", { status: "finished", claimedAtMs: 10_000 });
    expect(selectTaskPresentation(finished, { nowMs: 70_000 }).elapsed).toBeNull();
  });
});

describe("Task presentation context edge cases", () => {
  it("keeps blocker detail only when the upstream Task still matches the blocking status", () => {
    const upstream = makeSnapshot("up_1", {
      status: "running",
      claimedWorkerId: "w_running",
      workerOnline: true,
      updatedAtMs: 50,
      rounds: emptyRoundStats({ current: 1, observed: 1 }),
    });
    const downstream = makeSnapshot("down_1", {
      status: "held",
      blockedBy: [{ taskId: upstream.id, status: "running", condition: "finished" }],
    });
    const graph = buildTaskRelationIndex([upstream]);
    const workers = [makeWorker("w_running", { name: "runner" })];
    const withDetail = selectTaskPresentation(downstream, { graph, workers });
    expect(withDetail.blockerDetail).toEqual({ worker: "runner", plan: undefined, waitingOn: undefined });

    const stale = makeSnapshot("down_2", {
      status: "held",
      blockedBy: [{ taskId: upstream.id, status: "queued", condition: "finished" }],
    });
    expect(selectTaskPresentation(stale, { graph, workers }).blockerDetail).toBeNull();
  });

  it("marks only unprovided capabilities as missing and prefers immutable claimed routing", () => {
    const record = makeTaskRecord("t_caps", {
      status: "queued",
      task: { routing: { requiredCapabilities: ["gpu", "cpu"] } },
    });
    const workers = [
      makeWorker("w_gpu", { inventory: { slots: 2, capabilities: ["gpu"], executors: [] } }),
      makeWorker("w_cpu", { inventory: { slots: 2, capabilities: ["cpu", "gpu"], executors: [] } }),
    ];
    const presentation = selectTaskPresentation(record, { workers });
    expect(presentation.missingCapabilities).toEqual([]);
    expect(presentation.satisfiedCapabilities).toEqual(["gpu", "cpu"]);
    expect(presentation.signal.tone).toBe("worker");

    const claimed = makeSnapshot("t_claimed", {
      status: "running",
      claimedWorkerId: "w_gpu",
      updatedAtMs: 20,
      rounds: emptyRoundStats({ current: 1, observed: 1 }),
    });
    const inherited = selectTaskPresentation(claimed, {
      workers,
      factsById: new Map([[claimed.id, {
        updatedAtMs: 19,
        routing: { requiredCapabilities: ["gpu"], preferredExecutorKind: "pi" },
        rounds: emptyRoundStats(),
      }]]),
    });
    expect(inherited.requiredCapabilities).toEqual(["gpu"]);
    expect(inherited.executorKind).toBe("pi");
    expect(inherited.executorPreferred).toBe(true);
    expect(inherited.routingPending).toBe(false);
  });

  it("exposes the current step only when connected, online and the plan is current", () => {
    const task = makeSnapshot("t_plan", {
      status: "running",
      claimedWorkerId: "w",
      workerOnline: true,
      updatedAtMs: 30,
      rounds: emptyRoundStats({ current: 1, observed: 1, settled: 0, knownSteps: 1 }),
    });
    const plan = {
      steps: [],
      weighted: undefined,
      updatedAtMs: 30,
      number: 1,
      startedAtMs: 1,
      settled: null,
      recent: null,
      timing: null,
      completedSteps: 0,
      knownSteps: 1,
      focus: "Build",
      note: null,
      additional: 0,
      remaining: [],
    };
    const roundsById = new Map([[task.id, plan]]);
    const workers = [makeWorker("w", { online: true })];
    expect(selectTaskPresentation(task, { roundsById, workers, connected: true }).currentStep).toBe("Build");
    expect(selectTaskPresentation(task, { roundsById, workers, connected: false }).currentStep).toBeNull();
  });

  it("derives blocking rows and downstream tasks from the served graph", () => {
    const upstream = makeSnapshot("up", { status: "queued" });
    const downstream = makeSnapshot("down", {
      status: "held",
      dependencies: [{ taskId: upstream.id, condition: "finished" }],
      blockedBy: [{ taskId: upstream.id, status: upstream.status, condition: "finished" }],
    });
    const graph = buildTaskRelationIndex([upstream, downstream]);
    const presentation = selectTaskPresentation(downstream, { graph });
    expect(presentation.blockers).toMatchObject([{ id: "up", title: "Task up" }]);
    expect(presentation.signal.text).toBe("Blocked by Task up");
    expect(selectTaskPresentation(upstream, { graph }).downstreamTasks.map((row) => row.id)).toEqual(["down"]);
    expect([...relatedTaskIds(graph, upstream.id)].sort()).toEqual(["down", "up"]);
  });
});
