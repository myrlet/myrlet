/**
 * Shared Task presentation: one selector's truthful priority order, Worker
 * assignment vs preference, and the graph index used by every surface.
 */

import { describe, expect, it } from "vitest";

import { makeSnapshot, makeTaskRecord, makeWorker } from "../test/fixtures";
import {
  buildTaskRelationIndex,
  compareSlotOrder,
  hasEligibleWorker,
  progressPresentation,
  relatedTaskIds,
  selectTaskPresentation,
} from "./taskPresentation";

const workers = [
  makeWorker("w_gpu", { name: "gpu-box", inventory: { slots: 2, capabilities: ["gpu"], executors: [] } }),
  makeWorker("w_cpu", { name: "cpu-box", inventory: { slots: 1, capabilities: [], executors: [] } }),
];

describe("Task presentation signal priority", () => {
  it("keeps unknown routing neutral and preserves immutable hints during refresh", () => {
    const task = makeSnapshot("loading", { status: "queued", updatedAtMs: 10 });
    const pending = selectTaskPresentation(task, { workers, factsById: new Map() });
    expect(pending.routingPending).toBe(true);
    expect(pending.signal.tone).toBe("checking");
    expect(selectTaskPresentation(task, { workers, factsById: new Map([[task.id, null]]) }).signal.text).toBe("Routing unavailable");
    const routing = { preferredWorkerId: "w_gpu", requiredCapabilities: ["gpu", "ios", "android"] };
    const refreshed = selectTaskPresentation(task, { workers, factsById: new Map([[task.id, { updatedAtMs: 9, routing, progress: null }]]) });
    expect(refreshed.routingPending).toBe(false);
    expect(refreshed.worker.kind).toBe("preferred");
    expect(refreshed.signal.text).toBe("Missing capability · ios +1");
    expect(refreshed.signal.ariaText).toContain("android");
  });

  it("uses the same routing evidence for a staging card and its detail", () => {
    const routing = { preferredWorkerId: "w_gpu", requiredCapabilities: ["fpga"] };
    const record = makeTaskRecord("held", { status: "held", task: { routing } });
    const snapshot = makeSnapshot(record.id, { status: "held", updatedAtMs: record.updatedAtMs });
    const factsById = new Map([[record.id, { routing, progress: null, updatedAtMs: record.updatedAtMs }]]);
    const card = selectTaskPresentation(snapshot, { workers, factsById });
    const detail = selectTaskPresentation(record, { workers });
    expect(card.worker).toEqual(detail.worker);
    expect(card.worker.kind).toBe("preferred");
    expect(card.signal).toEqual(detail.signal);
    expect(card.signal.tone).toBe("missing-capability");
  });

  it("states a missing capability before any other queue reason", () => {
    // Snapshots carry no routing hints; the record form is the one with caps.
    const record = makeTaskRecord("t_cap", {
      status: "queued",
      task: { routing: { requiredCapabilities: ["tpu"] } },
    });
    const presentation = selectTaskPresentation(record, { workers });
    expect(presentation.signal.tone).toBe("missing-capability");
    expect(presentation.signal.text).toBe("Missing capability · tpu");
  });

  it("does not call a missing capability when no Worker record is loaded", () => {
    const record = makeTaskRecord("t_unknown", {
      status: "queued",
      task: { routing: { requiredCapabilities: ["tpu"] } },
    });
    const presentation = selectTaskPresentation(record, { workers: [] });
    expect(presentation.signal.tone).toBe("worker");
    expect(presentation.signal.text).toBe("Waiting for a Worker to claim");
  });

  it("orders blocked by short id before a slot wait", () => {
    const held = makeSnapshot("t_held", {
      status: "held",
      blockedBy: [
        { taskId: "AAAAAA000001", status: "dispatched" },
        { taskId: "BBBBBB000002", status: "queued" },
        { taskId: "CCCCCC000003", status: "held" },
      ],
    });
    expect(selectTaskPresentation(held).signal.text).toBe(
      "Blocked by AAAAAA000001, BBBBBB000002 +1",
    );

    const fullWorker = makeWorker("w_full", {
      activeTasks: 1,
      inventory: { slots: 1, capabilities: ["gpu"], executors: [] },
    });
    const record = makeTaskRecord("t_slot", {
      status: "queued",
      task: { routing: { requiredCapabilities: ["gpu"] } },
    });
    expect(selectTaskPresentation(record, { workers: [fullWorker] }).signal.text).toBe(
      "Waiting for a free Slot",
    );

    const preferredAtCapacity = makeTaskRecord("t_pref_full", {
      status: "queued",
      task: { routing: { preferredWorkerId: "w_full" } },
    });
    expect(selectTaskPresentation(preferredAtCapacity, { workers: [fullWorker] }).signal.text).toBe(
      "Waiting for a free Slot",
    );

    const unconstrained = makeTaskRecord("t_slot_generic", { status: "queued" });
    expect(selectTaskPresentation(unconstrained, { workers: [fullWorker] }).signal.text).toBe(
      "Waiting for a free Slot",
    );
  });

  it("prefers a claimed Worker over a Worker wait, and a preference over generic", () => {
    const claimed = makeSnapshot("t_claim", {
      status: "dispatched",
      claimedWorkerId: "w_gpu",
      progressSummary: { resolvedSteps: 1, totalSteps: 4, percentage: 25 },
    });
    const claimedPresentation = selectTaskPresentation(claimed, { workers });
    expect(claimedPresentation.worker.kind).toBe("assigned");
    expect(claimedPresentation.worker.online).toBe(true);
    expect(claimedPresentation.signal.text).toBe("1/4 steps");

    const preferred = makeTaskRecord("t_pref", {
      status: "queued",
      task: { routing: { preferredWorkerId: "w_cpu" } },
    });
    const preferredPresentation = selectTaskPresentation(preferred, { workers });
    expect(preferredPresentation.worker.kind).toBe("preferred");
    expect(preferredPresentation.worker.label).toBe("cpu-box");
    expect(preferredPresentation.signal.text).toBe("Waiting for a Worker to claim");
  });

  it("keeps a draft truthful and an unclaimed Task unattributed", () => {
    const draft = makeSnapshot("t_draft", { status: "draft" });
    const presentation = selectTaskPresentation(draft);
    expect(presentation.signal.tone).toBe("draft");
    expect(presentation.worker.kind).toBe("unclaimed");
    expect(presentation.worker.label).toBe("Unclaimed");
    expect(presentation.worker.online).toBeNull();
    expect(presentation.worker.title).toContain("Captured draft");
  });

  it("reports unknown presence for a claim whose Worker record is not loaded", () => {
    const task = makeSnapshot("t_orphan", {
      status: "dispatched",
      claimedWorkerId: "w_missing",
    });
    const presentation = selectTaskPresentation(task, { workers });
    expect(presentation.worker.kind).toBe("assigned");
    expect(presentation.worker.online).toBeNull();
    expect(presentation.worker.title).toContain("presence unknown");
  });
});

describe("progress presentation", () => {
  it("never derives segments without a summary, and only marks a frontier while dispatched", () => {
    expect(progressPresentation(null, "queued").kind).toBe("none");
    expect(progressPresentation(null, "dispatched").kind).toBe("indeterminate");

    const finished = progressPresentation({ resolvedSteps: 1, totalSteps: 3, percentage: 33 }, "finished");
    expect(finished.segments).toEqual(["filled", "pending", "pending"]);
    expect(finished.hasActiveStep).toBe(false);

    const running = progressPresentation({ resolvedSteps: 1, totalSteps: 3, percentage: 33 }, "dispatched");
    expect(running.segments).toEqual(["filled", "pending", "pending"]);
    expect(running.hasActiveStep).toBe(false);
  });

  it("clamps an out-of-range summary instead of inventing a percentage", () => {
    const clamped = progressPresentation({ resolvedSteps: 9, totalSteps: 3, percentage: null }, "queued");
    expect(clamped.resolvedSteps).toBe(3);
    expect(clamped.segments).toEqual(["filled", "filled", "filled"]);
  });
});

describe("relation index", () => {
  const tasks = [
    makeSnapshot("AAAAAA000001", { status: "finished" }),
    makeSnapshot("BBBBBB000002", { parentTaskId: "AAAAAA000001", dependencies: ["AAAAAA000001"] }),
    makeSnapshot("CCCCCC000003", { sourceTaskId: "AAAAAA000001" }),
    makeSnapshot("DDDDDD000004", { dependencies: ["AAAAAA000001", "BBBBBB000002"] }),
  ];

  it("indexes upstream, downstream, children, and retries from one global set", () => {
    const index = buildTaskRelationIndex(tasks);
    expect(index.dependenciesById.get("DDDDDD000004")).toEqual(["AAAAAA000001", "BBBBBB000002"]);
    expect(index.dependedOnBy.get("AAAAAA000001")?.map((row) => row.id)).toEqual([
      "BBBBBB000002",
      "DDDDDD000004",
    ]);
    expect(index.childrenByParent.get("AAAAAA000001")?.map((row) => row.id)).toEqual(["BBBBBB000002"]);
    expect(index.sourcedBy.get("AAAAAA000001")?.map((row) => row.id)).toEqual(["CCCCCC000003"]);
  });

  it("relates the selection one hop in both directions and keeps itself", () => {
    const index = buildTaskRelationIndex(tasks);
    expect([...relatedTaskIds(index, "AAAAAA000001")].sort()).toEqual([
      "AAAAAA000001",
      "BBBBBB000002",
      "CCCCCC000003",
      "DDDDDD000004",
    ]);
    expect([...relatedTaskIds(index, "BBBBBB000002")].sort()).toEqual([
      "AAAAAA000001",
      "BBBBBB000002",
      "DDDDDD000004",
    ]);
    expect(relatedTaskIds(index, null).size).toBe(0);
  });
});

describe("slot order and eligibility", () => {
  it("sorts numeric Slot ids stably, tasks without a slot last", () => {
    const rows = [
      { slotId: "slot-10", id: "a" },
      { slotId: null, id: "b" },
      { slotId: "slot-2", id: "c" },
      { slotId: "slot-2", id: "d" },
    ];
    expect([...rows].sort(compareSlotOrder).map((row) => row.id)).toEqual(["c", "d", "a", "b"]);
  });

  it("requires an online approved Worker that reports every capability", () => {
    expect(hasEligibleWorker(workers, ["gpu"])).toBe(true);
    expect(hasEligibleWorker(workers, ["tpu"])).toBe(false);
    expect(hasEligibleWorker([], ["gpu"])).toBe(false);
    expect(
      hasEligibleWorker(
        [makeWorker("w_off", { online: false, inventory: { slots: 1, capabilities: ["gpu"], executors: [] } })],
        ["gpu"],
      ),
    ).toBe(false);
  });
});
