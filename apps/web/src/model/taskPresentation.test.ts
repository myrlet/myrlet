/**
 * Shared Task presentation: one selector's truthful priority order, Worker
 * assignment vs preference, and the graph index used by every surface.
 */

import { describe, expect, it } from "vitest";

import { emptyRoundStats, makeSnapshot, makeTaskRecord, makeWorker } from "../test/fixtures";
import type { RoundStats } from "../api/types";
import { buildTaskRelationIndex, relatedTaskIds } from "./taskRelations";
import { compareSlotOrder, hasEligibleWorker } from "./taskRouting";
import { progressPresentation } from "./taskProgress";
import { selectTaskPresentation } from "./taskPresentation";

/** Derived Round statistics with a reported step count. */
function rounds(completedSteps: number, knownSteps: number, extra: Partial<RoundStats> = {}): RoundStats {
  return emptyRoundStats({ observed: 1, settled: 1, completedSteps, knownSteps, ...extra });
}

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
    const stale = selectTaskPresentation(task, { workers, factsById: new Map([[task.id, { updatedAtMs: 9, routing, rounds: emptyRoundStats() }]]) });
    expect(stale.routingPending).toBe(true);
    expect(stale.worker.kind).toBe("unclaimed");
    expect(stale.signal.tone).toBe("checking");
    expect(stale.signal.text).toBe("Checking worker availability…");
    const fresh = selectTaskPresentation(task, { workers, factsById: new Map([[task.id, { updatedAtMs: 10, routing, rounds: emptyRoundStats() }]]) });
    expect(fresh.routingPending).toBe(false);
    expect(fresh.worker.kind).toBe("preferred");
    expect(fresh.signal.text).toBe("Missing capability · ios +1");
    expect(fresh.signal.ariaText).toContain("android");
  });

  it("keeps immutable routing hints for a claimed Task after a newer progress update", () => {
    const task = makeSnapshot("t_claimed_stale", {
      status: "running",
      claimedWorkerId: "w_gpu",
      updatedAtMs: 20,
    });
    const routing = { preferredExecutorKind: "codex" as const };
    const presentation = selectTaskPresentation(task, {
      workers,
      factsById: new Map([[task.id, { updatedAtMs: 19, routing, rounds: emptyRoundStats() }]]),
    });
    expect(presentation.routingPending).toBe(false);
    expect(presentation.executorKind).toBe("codex");
  });

  it("uses the same routing evidence for a staging card and its detail", () => {
    const routing = { preferredWorkerId: "w_gpu", requiredCapabilities: ["fpga"] };
    const record = makeTaskRecord("held", { status: "held", task: { routing } });
    const snapshot = makeSnapshot(record.id, { status: "held", updatedAtMs: record.updatedAtMs });
    const factsById = new Map([[record.id, { routing, rounds: emptyRoundStats(), updatedAtMs: record.updatedAtMs }]]);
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

  it("keeps a blocking dependency ahead of a missing capability for a held Task", () => {
    const record = makeTaskRecord("t_held_blocked", {
      status: "held",
      blockedBy: [{ taskId: "AAAAAA000001", status: "queued", condition: "finished" as const }],
      task: { routing: { requiredCapabilities: ["tpu"] } },
    });
    const presentation = selectTaskPresentation(record, { workers });
    expect(presentation.signal.tone).toBe("blocked");
    expect(presentation.signal.text).toBe("Blocked by 1 task");
    expect(presentation.signal.ariaText).toContain("AAAAAA000001 (Queued)");
    const graph = buildTaskRelationIndex([makeSnapshot("AAAAAA000001", { title: "Build release" })]);
    expect(selectTaskPresentation(record, { graph }).signal.text).toBe("Blocked by Build release");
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

  it("summarizes multiple blockers with their first two IDs and statuses", () => {
    const held = makeSnapshot("t_held", {
      status: "held",
      blockedBy: [
        { taskId: "AAAAAA000001", status: "running", condition: "finished" as const },
        { taskId: "BBBBBB000002", status: "queued", condition: "finished" as const },
        { taskId: "CCCCCC000003", status: "held", condition: "finished" as const },
      ],
    });
    expect(selectTaskPresentation(held).signal.text).toBe(
      "Blocked by 3 tasks",
    );

    expect(selectTaskPresentation(held).signal.ariaText).toContain("AAAAAA000001 (Running), BBBBBB000002 (Queued)");
  });

  it("identifies a slot wait", () => {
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

  it("does not wait for a Slot for a manual Task on Process-only Workers", () => {
    const processOnly = makeWorker("w_process", {
      inventory: { slots: 0, capabilities: [], executors: [{ kind: "process", models: [] }] },
    });
    const record = makeTaskRecord("t_manual_process", {
      status: "queued",
      task: { execution: { completionPolicy: "manual" } },
    });
    expect(selectTaskPresentation(record, { workers: [processOnly] }).signal.text).toBe(
      "Waiting for a Worker to claim",
    );

    const snapshot = makeSnapshot(record.id, { status: "queued", updatedAtMs: record.updatedAtMs });
    const factsById = new Map([[record.id, {
      updatedAtMs: record.updatedAtMs,
      routing: record.task.routing,
      rounds: emptyRoundStats(),
      completionPolicy: "manual" as const,
    }]]);
    expect(selectTaskPresentation(snapshot, { workers: [processOnly], factsById }).signal.text).toBe(
      "Waiting for a Worker to claim",
    );
  });

  it("prefers a claimed Worker over a Worker wait, and a preference over generic", () => {
    const claimed = makeSnapshot("t_claim", {
      status: "running",
      claimedWorkerId: "w_gpu",
      workerOnline: true,
      controlAvailable: true,
      rounds: rounds(1, 4),
    });
    const claimedPresentation = selectTaskPresentation(claimed, { workers });
    expect(claimedPresentation.worker.kind).toBe("assigned");
    expect(claimedPresentation.worker.online).toBe(true);
    expect(claimedPresentation.signal.text).toBe("Running · 1/4 steps");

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
      status: "running",
      claimedWorkerId: "w_missing",
    });
    const presentation = selectTaskPresentation(task, { workers });
    expect(presentation.worker.kind).toBe("assigned");
    expect(presentation.worker.online).toBeNull();
    expect(presentation.worker.title).toContain("presence unknown");
  });
});

describe("progress presentation", () => {
  it("never derives segments without Round stats, and only marks a frontier while running", () => {
    expect(progressPresentation(null, "queued").kind).toBe("none");
    expect(progressPresentation(null, "running").kind).toBe("indeterminate");
    expect(progressPresentation(emptyRoundStats(), "running").kind).toBe("indeterminate");

    const finished = progressPresentation(rounds(1, 3), "finished");
    expect(finished.kind).toBe("steps");
    expect(finished.completedSteps).toBe(1);
    expect(finished.knownSteps).toBe(3);
    expect(finished.hasActiveStep).toBe(false);

    const running = progressPresentation(rounds(1, 3), "running");
    expect(running.hasActiveStep).toBe(true);

    // Idle and closing keep their last reported marks static.
    expect(progressPresentation(rounds(1, 3), "idle").hasActiveStep).toBe(false);
    expect(progressPresentation(rounds(1, 3), "closing").hasActiveStep).toBe(false);
  });

  it("clamps out-of-range stats instead of inventing a percentage", () => {
    const clamped = progressPresentation(rounds(9, 3), "queued");
    expect(clamped.completedSteps).toBe(3);
    expect(clamped.knownSteps).toBe(3);
  });
});

describe("relation index", () => {
  const tasks = [
    makeSnapshot("AAAAAA000001", { status: "finished" }),
    makeSnapshot("BBBBBB000002", { parentTaskId: "AAAAAA000001", dependencies: [{ taskId: "AAAAAA000001", condition: "finished" as const }] }),
    makeSnapshot("CCCCCC000003", { sourceTaskId: "AAAAAA000001" }),
    makeSnapshot("DDDDDD000004", { dependencies: [{ taskId: "AAAAAA000001", condition: "finished" as const }, { taskId: "BBBBBB000002", condition: "finished" as const }] }),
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

it("distinguishes scheduled and manual repeats without releasing a draft by its clock", () => {
  const scheduled = makeSnapshot("schedule", { status: "draft", triggerAtMs: 0, repeatEverySeconds: 86400 });
  const due = selectTaskPresentation(scheduled, { nowMs: 60000 });
  expect(due.status).toBe("draft");
  expect(due.signal.text).toContain("Every day");
  expect(due.signal.ariaText).toMatch(/Scheduled for .* local time/);
  expect(selectTaskPresentation(makeTaskRecord("repeating", { status: "draft", task: { repeat: true } })).signal.text)
    .toBe("Manual trigger · Repeats");
  const manual = makeSnapshot("manual", { status: "draft" });
  expect(selectTaskPresentation(manual).signal.text).toBe("Manual trigger");
  expect(selectTaskPresentation(makeTaskRecord("once", { status: "draft", task: { repeat: true, triggerAtMs: 3000 } })).signal.text)
    .toContain("Next draft is manual");
});

it("does not infer a slot wait from the global fleet in a restricted Space", () => {
  const task = makeSnapshot("restricted", { status: "queued", spaceId: "private" });
  const full = makeWorker("full", { activeTasks: 1, inventory: { slots: 1, capabilities: [], executors: [] } });
  expect(selectTaskPresentation(task, { workers: [full] }).signal.text).toBe("Waiting for a Worker to claim");
});
