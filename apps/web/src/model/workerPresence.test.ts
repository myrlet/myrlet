// @vitest-environment node

/** Live presence and eligibility have separate owners. */

import { describe, expect, it } from "vitest";

import { makeWorker } from "../test/fixtures";
import { matchCapabilities } from "./taskRouting";
import { isWorkerOnline, isWorkerSchedulable } from "./workerPresence";

describe("isWorkerOnline", () => {
  it("treats a missing record as offline", () => {
    expect(isWorkerOnline(undefined)).toBe(false);
  });

  it("treats a connected, unrevoked, approved Worker as online", () => {
    expect(isWorkerOnline(makeWorker("w1"))).toBe(true);
  });

  it("treats a disconnected or revoked Worker as offline", () => {
    expect(isWorkerOnline(makeWorker("w1", { online: false }))).toBe(false);
    expect(isWorkerOnline(makeWorker("w1", { revoked: true }))).toBe(false);
    expect(isWorkerOnline(makeWorker("w1", { online: false, revoked: true }))).toBe(false);
  });

  it("separates the live connection from approval and delayed last-seen samples", () => {
    const pending = makeWorker("w1", { approval: "pending", online: true, lastSeenAtMs: null });
    expect(isWorkerOnline(pending)).toBe(true);
    expect(isWorkerSchedulable(pending)).toBe(false);
    expect(isWorkerSchedulable({ ...pending, approval: "approved" })).toBe(true);
  });

  it("keeps a draining Worker online without offering its capabilities for new claims", () => {
    const worker = makeWorker("gpu", {
      draining: true, activeTasks: 1,
      inventory: { slots: 16, capabilities: ["gpu"], executors: [{ kind: "pi", models: [] }] },
    });
    expect(isWorkerOnline(worker)).toBe(true);
    expect(isWorkerSchedulable(worker)).toBe(false);
    expect(matchCapabilities([worker], ["gpu"])).toEqual({ eligible: [], missing: ["gpu"] });
    expect(matchCapabilities([{ ...worker, draining: false }], ["gpu"]).missing).toEqual([]);
  });
});
