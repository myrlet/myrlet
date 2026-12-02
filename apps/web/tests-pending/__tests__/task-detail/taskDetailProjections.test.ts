/**
 * Unit coverage for the React-free Task Detail projection: the root-to-current
 * ancestry (missing parents, cycles, and the display bound).
 *
 * The two-tab panel renders relations inline instead of a mini-tree, so the
 * former mini-tree helpers are gone; only `buildAncestry` remains.
 */

import { describe, expect, it } from "vitest";

import { compareTasks } from "../../model/taskIndex";
import type { TaskRecord, TaskTreeResponse } from "../../api/types";
import { MAX_ANCESTRY_LENGTH, buildAncestry } from "../../components/taskDetail/projections";

function record(
  id: string,
  parentTaskId: string | null = null,
  options: { depth?: number; createdAtMs?: number } = {},
): TaskRecord {
  return {
    id,
    rootTaskId: "root",
    depth: options.depth ?? 1,
    status: "queued",
    ownerWorkerId: null,
    createdAtMs: options.createdAtMs ?? 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_000,
    finishedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    claimedAtMs: null,
    cancelState: null,
    cancelReason: null,
    progress: null,
    blockedBy: [],
    resultMarkdown: null,
    resultSha256: null,
    resultRecordedAtMs: null,
    harnessSummary: null,
    activityCount: 0,
    run: null,
    subtree: { total: 1, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
    task: {
      clientRef: null,
      parentTaskId,
      sourceTaskId: null,
      dependencies: [],
      workspaceId: "general",
      tags: [],
      title: id,
      prompt: `Work on ${id}.`,
      input: null,
      expectedOutput: null,
      externalReferences: [],
      routing: {},
      execution: {},
      metadata: {},
    },
  };
}

function tree(tasks: TaskRecord[], truncated = false): TaskTreeResponse {
  return { rootTaskId: "root", tasks, related: [], relatedTruncated: false, truncated };
}

describe("compareTasks", () => {
  it("orders by creation time, then Task ID as a stable tie-break", () => {
    const newer = record("a", null, { createdAtMs: 20 });
    const older = record("b", null, { createdAtMs: 10 });
    const tiedA = record("a", null, { createdAtMs: 10 });
    expect([newer, older, tiedA].sort(compareTasks).map((task) => task.id)).toEqual([
      "a",
      "b",
      "a",
    ]);
    expect(compareTasks(record("x"), record("x"))).toBe(0);
    expect(compareTasks(record("a"), record("b"))).toBeLessThan(0);
    expect(compareTasks(record("b"), record("a"))).toBeGreaterThan(0);
  });
});

describe("buildAncestry", () => {
  it("returns only the current Task when the tree read is absent or empty", () => {
    const child = record("child", "parent");
    expect(buildAncestry(child, null).map((task) => task.id)).toEqual(["child"]);
    expect(buildAncestry(child, tree([])).map((task) => task.id)).toEqual(["child"]);
  });

  it("walks root-to-current through the bounded tree read", () => {
    const tasks = [record("root"), record("mid", "root"), record("leaf", "mid")];
    const chain = buildAncestry(tasks[2], tree(tasks));
    expect(chain.map((task) => task.id)).toEqual(["root", "mid", "leaf"]);
  });

  it("stops at a parent the bounded read did not return", () => {
    const tasks = [record("mid", "outside"), record("leaf", "mid")];
    expect(buildAncestry(tasks[1], tree(tasks, true)).map((task) => task.id)).toEqual([
      "mid",
      "leaf",
    ]);
  });

  it("cuts a parent cycle instead of looping", () => {
    const tasks = [record("a", "b"), record("b", "a")];
    expect(buildAncestry(tasks[0], tree(tasks)).map((task) => task.id)).toEqual(["b", "a"]);
  });

  it("bounds the displayed ancestry even when the chain is longer", () => {
    const tasks: TaskRecord[] = [];
    for (let index = 0; index < MAX_ANCESTRY_LENGTH + 4; index += 1) {
      tasks.push(record(`t${index}`, index === 0 ? null : `t${index - 1}`));
    }
    const chain = buildAncestry(tasks[tasks.length - 1], tree(tasks));
    // The chain keeps the current Task and the nearest ancestors; it never
    // reaches the root once the display bound is hit.
    expect(chain).toHaveLength(MAX_ANCESTRY_LENGTH);
    expect(chain[chain.length - 1].id).toBe(`t${MAX_ANCESTRY_LENGTH + 3}`);
    expect(chain[0].id).toBe("t4");
  });

  it("prefers the tree read's own copy of the selected Task", () => {
    const fromTree = record("leaf", "mid");
    fromTree.task.title = "From tree";
    const tasks = [record("mid"), fromTree];
    const chain = buildAncestry(record("leaf", "mid"), tree(tasks));
    expect(chain[chain.length - 1].task.title).toBe("From tree");
  });
});
