// @vitest-environment node

/** Live presence and eligibility have separate owners. */

import { describe, expect, it } from "vitest";

import { makeWorker } from "../test/fixtures";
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
});
