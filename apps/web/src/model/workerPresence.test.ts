/** Worker presence: only a connected, unrevoked, approved Worker is online. */

import { describe, expect, it } from "vitest";

import { makeWorker } from "../test/fixtures";
import { isWorkerOnline } from "./workerPresence";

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

  it("never calls a pending Worker online, even while it is connected", () => {
    expect(isWorkerOnline(makeWorker("w1", { approval: "pending" }))).toBe(false);
  });
});
