import { describe, expect, it } from "vitest";
import type { RoundSummary } from "../api/types";
import { emptyRoundStats, makeSnapshot, makeWorker } from "../test/fixtures";
import { capacitySnapshot, metricsModel, type MetricTask } from "./metricsModel";

function finished(id: string, n: number, role: string | null = "dev"): MetricTask {
  const history: RoundSummary[] = Array.from({ length: n }, (_, i) => ({
    taskId: id, number: i + 1, startedAtMs: 10 + i * 20, endedAtMs: 20 + i * 20, reason: "idle",
    usage: { inputTokens: 8, outputTokens: 2, cacheReadTokens: 32, reasoningTokens: 7, cacheWriteTokens: 11 },
    requestId: null, completedSteps: 0, knownSteps: 0, hasResult: false,
  }));
  return { ...makeSnapshot(id, { role, status: "finished", createdAtMs: 0, finishedAtMs: 120,
    rounds: emptyRoundStats({ observed: n, settled: n, activeMs: n * 10 }) }), history, claimedAtMs: 10 };
}

describe("Space operations", () => {
  it("keeps empty denominators unknown and a measured zero distinct", () => {
    const empty = metricsModel([], null);
    expect(empty.whole).toMatchObject({ count: 0, active: null, uncached: null });
    expect(empty.units).toEqual([]);
    expect(empty.deliveries).toBeUndefined();
    expect(metricsModel([finished("zero", 0)], []).units[0]).toMatchObject({ active: 0, rounds: 0, uncached: null, hit: null });
  });

  it("decomposes only valid finished intervals; never borrows Worker names as roles", () => {
    const t = finished("one", 1, null);
    const model = metricsModel([{ ...t, claimedWorkerId: "dev" }, { ...t, role: undefined, claimedAtMs: null },
      { ...t, claimedAtMs: 115 }, { ...t, status: "failed" }, { ...t, status: "cancelled" }], []);
    expect(model.wall[0]).toMatchObject({ queue: 10, active: 10, wait: 100, total: 120, p50: [10, 10, 100, 120] });
    expect(model.wall[1].label).toBe("Unspecified");
    expect(model.whole.total).toBe(0);
    expect(model.failed).toHaveLength(1);
    expect(model.cancelled).toHaveLength(1);
  });

  it("separates whole-task and incremental development shares from standing review", () => {
    const data = metricsModel([finished("a", 1), finished("b", 3, "dev-codex"), finished("c", 5, "pr-review")], []);
    expect(data.clean).toMatchObject({ count: 1, total: 2, active: .25 });
    expect(data.whole).toMatchObject({ count: 1, total: 2, active: .75, uncached: .75 });
    expect(data.incremental).toMatchObject({ count: 1, total: 4, active: .25, uncached: .25 });
    expect(data.rounds.at(-1)).toMatchObject({ label: "pr-review", bucket: "R4+", usageN: 2, cache: 32, uncached: 10, active: 10 });
  });

  it("keeps every task in wait order and groups dense samples by the declared role", () => {
    const roles = ["dev", "dev-codex", "review", "review-long"];
    const tasks = Array.from({ length: 200 }, (_, i) => ({
      ...finished(`task-${i}`, 1, roles[i % roles.length]), finishedAtMs: 20 + i,
    }));
    const model = metricsModel(tasks, []);
    expect(model.wall[0].rows.map(r => r.task.id)).toEqual(tasks.map(t => t.id).reverse());
    expect(model.wall[0]).toMatchObject({ wait: 19_900, p50: [10, 10, 99, 119] });
    expect(model.wall.slice(1).map(r => [r.label, r.rows.length])).toEqual(roles.map(role => [role, 50]).reverse());
    expect(model.measuredRounds).toBe(200);
    expect(model.whole.total).toBe(100);
  });

  it("uses nearest rank, not a mean; partial task sums never substitute for telemetry", () => {
    const a = finished("a", 1), b = finished("b", 3);
    b.rounds.usage = a.history![0].usage;
    b.history![0].usage = null;
    const model = metricsModel([a, b], []);
    expect(model.units[0]).toMatchObject({ active: 10, rounds: 1, usageN: 1, uncached: 10, cacheN: 1, hit: .8 });
    expect(model.whole).toMatchObject({ usageN: 0, usageTotal: 1, uncached: null });
    expect(model.incremental).toMatchObject({ usageN: 1, usageTotal: 3, uncached: 1 / 3 });
    const partial = metricsModel([{ ...b, history: b.history!.slice(0, 2) }], []);
    expect(partial.units[0].uncached).toBeNull();
    expect(partial.incremental).toMatchObject({ active: null, uncached: null });
  });

  it("keeps missing output independent of cache, and excludes open rounds", () => {
    const t = finished("a", 2);
    t.history![0].usage!.outputTokens = null;
    expect(metricsModel([t], []).units[0]).toMatchObject({ usageN: 0, hit: .8 });
    t.history![1].endedAtMs = null;
    const live = metricsModel([{ ...t, status: "running" }], []);
    expect(live.rounds[0]).toMatchObject({ uncached: null, usageN: 0, cacheN: 1 });
    expect(live.rounds[1].pool).toHaveLength(0);
    expect(live.units).toHaveLength(0);
  });

  it("counts deliveries, not messages, preserving mixed and missing targets", () => {
    const { deliveries } = metricsModel([], [{ deliveries: [] }, { deliveries: [
      { target: "a", outcome: "rejected" }, { target: "b", outcome: "skipped_finished" }, { target: "c", outcome: "inbox" },
    ] }]);
    expect(deliveries?.map(([outcome]) => outcome)).toEqual(["rejected", "skipped_finished", "inbox"]);
  });
});

describe("capacity", () => {
  const idle = makeSnapshot("i", { status: "idle", claimedWorkerId: "alpha", slotId: "slot-1" });
  it("matches global claims across Spaces, counting idle and protected claims but only the selected queue", () => {
    const data = capacitySnapshot([makeWorker("alpha", { activeTasks: 2 })], [idle,
      { ...idle, id: "b", spaceId: "other", slotId: "slot-2", status: "cancelled" },
      makeSnapshot("q"), makeSnapshot("other", { spaceId: "other" })], "general");
    expect(data).toMatchObject({ running: 0, idle: 1, other: 1, free: 0, queued: 1 });
    expect(data.rows[0].cells).toEqual(["idle", "cancelled"]);
  });

  it("falls back to aggregate capacity above 12 slots", () => {
    const w = makeWorker("alpha", { inventory: { slots: 24, capabilities: [], executors: [] }, activeTasks: 1 });
    expect(capacitySnapshot([w], [idle], "general").rows[0]).toMatchObject({ used: 1, free: 23, cells: null });
  });

  it("excludes offline, draining, conflicting and unknown inventory instead of inventing free slots", () => {
    const c = capacitySnapshot([makeWorker("offline", { online: false }), makeWorker("drain", { draining: true }),
      makeWorker("alpha"), makeWorker("unknown", { inventory: null })], [idle], "general");
    expect(c).toMatchObject({ counted: 0, running: null, idle: null, free: null });
    expect(c.rows.every(w => w.cells === null)).toBe(true);
  });
});
