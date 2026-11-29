/**
 * Fact honesty: status wording, run duration, and tree filtering always render
 * the truth the design system promises.
 */

import { describe, expect, it } from "vitest";

import { TASK_STATUS_META, formatDuration } from "../../format";
import { buildTaskTreeRows } from "../../model/taskTree";
import { taskSummary } from "../support/fixtures";

describe("format.ts fact honesty", () => {
  it("labels a finished Task as Handling ended, never as a verdict", () => {
    const finished = TASK_STATUS_META.finished;
    expect(finished.label).toBe("Handling ended");
    expect(finished.label).not.toBe("Completed");
    expect(finished.label).not.toBe("Succeeded");
    expect(finished.terminal).toBe(true);
    expect(finished.description.toLowerCase()).toContain("not a success verdict");
  });

  it("states a run duration only from both Harness timestamps", () => {
    expect(formatDuration(1_000, 61_000)).toBe("1m");
    expect(formatDuration(0, 95_000)).toBe("1m 35s");
    expect(formatDuration(0, 3_600_000)).toBe("1h");
    expect(formatDuration(0, 3_900_000)).toBe("1h 5m");
    expect(formatDuration(0, 42_000)).toBe("42s");
    // Missing start or end is unknown, never an estimate.
    expect(formatDuration(null, 10_000)).toBe("—");
    expect(formatDuration(10_000, null)).toBe("—");
  });

  it("keeps the ancestor chain visible when filtering on a descendant title", () => {
    const root = taskSummary({ id: "t1", title: "Prepare release" });
    const child = taskSummary({ id: "t2", title: "Run unit tests", parentTaskId: "t1", depth: 2 });
    const grandchild = taskSummary({
      id: "t3",
      title: "Run wasm tests",
      parentTaskId: "t2",
      depth: 3,
    });
    const unrelated = taskSummary({ id: "t4", title: "Unrelated root" });

    const unfiltered = buildTaskTreeRows([root, child, grandchild, unrelated], new Set());
    expect(unfiltered.map((row) => row.id)).toEqual(["t1", "t4"]);

    const filtered = buildTaskTreeRows(
      [root, child, grandchild, unrelated],
      new Set(),
      { query: "wasm" },
    );

    expect(filtered.map((row) => row.id)).toEqual(["t1", "t2", "t3"]);
    expect(filtered.map((row) => row.depth)).toEqual([0, 1, 2]);
    expect(filtered.map((row) => row.expanded)).toEqual([true, true, false]);
    expect(filtered[2]?.matchesFilter).toBe(true);
    expect(filtered[0]?.matchesFilter).toBe(false);
  });
});
