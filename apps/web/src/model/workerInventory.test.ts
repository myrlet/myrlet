/** Reported Executor model lists: association, order, and the default-model case. */

import { describe, expect, it } from "vitest";

import { makeWorker } from "../test/fixtures";
import {
  normalizeOsFamily,
  workerExecutorKinds,
  workerExecutors,
  workerOsFamily,
  workerSlots,
} from "./workerInventory";

describe("worker inventory executors", () => {
  it("keeps each Executor's declared models associated with its kind", () => {
    const worker = makeWorker("w1", {
      inventory: {
        slots: 4,
        capabilities: ["docker"],
        executors: [
          { kind: "claude", models: ["claude-sonnet-5-5", "claude-opus-5-5"] },
          { kind: "codex", models: [] },
          { kind: "pi", models: ["pi-model-a"] },
        ],
      },
    });

    expect(workerExecutorKinds(worker)).toEqual(["claude", "codex", "pi"]);
    expect(workerExecutors(worker)[0].models).toEqual([
      "claude-sonnet-5-5",
      "claude-opus-5-5",
    ]);
    expect(workerExecutors(worker)[1].models).toEqual([]);
    expect(workerExecutors(worker)[2].models).toEqual(["pi-model-a"]);
  });

  it("treats an empty list as the Harness default, not a missing Executor", () => {
    const worker = makeWorker("w1");
    expect(workerExecutors(worker)).toEqual([{ kind: "claude", models: [] }]);
  });

  it("reports no Executors before the first inventory report", () => {
    const worker = makeWorker("w1", { inventory: null });
    expect(workerSlots(worker)).toBe(0);
    expect(workerExecutors(worker)).toEqual([]);
    expect(workerExecutorKinds(worker)).toEqual([]);
  });
});

describe("worker OS family", () => {
  it("keeps only bounded canonical OS families and treats missing or unrecognized as unknown", () => {
    expect(normalizeOsFamily("linux")).toBe("linux");
    expect(normalizeOsFamily("macos")).toBe("macos");
    expect(normalizeOsFamily("windows")).toBe("windows");
    expect(normalizeOsFamily("android")).toBe("android");
    expect(normalizeOsFamily("ios")).toBe("ios");
    for (const value of [undefined, null, "", "solaris", "Linux", 1]) {
      expect(normalizeOsFamily(value)).toBeNull();
    }
    expect(
      workerOsFamily(makeWorker("w1", {
        inventory: { slots: 2, capabilities: [], executors: [], osFamily: "linux" },
      })),
    ).toBe("linux");
    expect(workerOsFamily(makeWorker("w1"))).toBeNull();
    expect(
      workerOsFamily(makeWorker("w1", {
        inventory: { slots: 2, capabilities: [], executors: [], osFamily: "solaris" as never },
      })),
    ).toBeNull();
  });
});
