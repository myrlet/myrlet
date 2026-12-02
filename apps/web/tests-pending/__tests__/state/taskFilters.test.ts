/**
 * Workspace filter model: perspective, multi-select statuses, query, sort.
 *
 * The perspective is the operational default — a fresh visit shows the three
 * moving states, never terminal history. Every rule here is a pure projection
 * over Hub facts; nothing infers an outcome.
 */

import { describe, expect, it } from "vitest";

import type { SnapshotTaskSummary, TaskStatus } from "../../api/types";
import { progressSummary, taskSummary } from "../support/fixtures";
import {
  ACTIVE_STATUSES,
  EMPTY_STATUSES,
  filterTasks,
  matchesTaskFilters,
  nextSort,
  sortTasks,
  toggleStatus,
  type TaskFilterSelection,
} from "../../model/taskFilters";

function task(
  overrides: Partial<SnapshotTaskSummary> & { id: string; status: TaskStatus },
): SnapshotTaskSummary {
  return taskSummary(overrides);
}

const TASKS: readonly SnapshotTaskSummary[] = [
  task({ id: "held-1", title: "Held one", status: "held" }),
  task({ id: "queued-1", title: "Queued one", status: "queued" }),
  task({ id: "running", title: "Running build", status: "dispatched", claimedWorkerId: "wkr_a" }),
  task({ id: "ended", title: "Ended one", status: "finished", updatedAtMs: 1_000 }),
  task({ id: "cancelled", title: "Cancelled one", status: "cancelled" }),
];

const ALL: TaskFilterSelection = { perspective: "all", statuses: EMPTY_STATUSES, query: "" };
const ACTIVE: TaskFilterSelection = { perspective: "active", statuses: EMPTY_STATUSES, query: "" };

const ids = (list: readonly SnapshotTaskSummary[]): string[] => list.map((item) => item.id);

describe("task filters", () => {
  it("keeps the Active perspective to the three moving states", () => {
    expect(ids(filterTasks(TASKS, ACTIVE))).toEqual(["held-1", "queued-1", "running"]);
    expect(ids(filterTasks(TASKS, ALL))).toHaveLength(5);
    expect(ACTIVE_STATUSES).toEqual(["held", "queued", "dispatched"]);
  });

  it("narrows within the perspective with a status set, never outside it", () => {
    const dispatchedAndHeld: TaskFilterSelection = {
      perspective: "all",
      statuses: new Set<TaskStatus>(["dispatched", "held"]),
      query: "",
    };
    expect(ids(filterTasks(TASKS, dispatchedAndHeld))).toEqual(["held-1", "running"]);

    // A terminal status in the set is still excluded by the Active perspective.
    const guarded: TaskFilterSelection = {
      perspective: "active",
      statuses: new Set<TaskStatus>(["finished", "held"]),
      query: "",
    };
    expect(ids(filterTasks(TASKS, guarded))).toEqual(["held-1"]);
  });

  it("matches the query against title, id, workspace, and Worker", () => {
    expect(ids(filterTasks(TASKS, { ...ALL, query: "running" }))).toEqual(["running"]);
    expect(ids(filterTasks(TASKS, { ...ALL, query: "wkr_a" }))).toEqual(["running"]);
    expect(ids(filterTasks(TASKS, { ...ALL, query: "QUEUED" }))).toEqual(["queued-1"]);
    expect(filterTasks(TASKS, { ...ALL, query: "   " })).toHaveLength(5);
  });

  it("toggles one status without mutating the current set", () => {
    const first = toggleStatus(EMPTY_STATUSES, "held");
    expect([...first]).toEqual(["held"]);
    const second = toggleStatus(first, "queued");
    expect([...second].sort()).toEqual(["held", "queued"]);
    expect([...first]).toEqual(["held"]);
    expect([...toggleStatus(second, "held")]).toEqual(["queued"]);
  });

  it("sorts by attention first, then progress and update time", () => {
    const byStatus = sortTasks(TASKS, { key: "status", direction: "asc" });
    expect(ids(byStatus)).toEqual(["held-1", "running", "queued-1", "cancelled", "ended"]);

    const withProgress = [
      task({ id: "p0", status: "dispatched", progressSummary: progressSummary({ resolvedSteps: 0, totalSteps: 4, percentage: 0 }) }),
      task({ id: "p2", status: "dispatched", progressSummary: progressSummary({ resolvedSteps: 2, totalSteps: 4, percentage: 50 }) }),
      task({ id: "none", status: "dispatched" }),
    ];
    expect(ids(sortTasks(withProgress, { key: "progress", direction: "desc" }))).toEqual([
      "p2",
      "p0",
      "none",
    ]);

    /* Every fixture shares one updatedAtMs, so the stable tie-break by id
       decides; the newest fixture still leads when it alone is newer. */
    const newest = task({ id: "fresh", status: "dispatched", updatedAtMs: 1_800_000_000_000 });
    expect(ids(sortTasks([...TASKS, newest], { key: "updated", direction: "desc" }))[0]).toBe(
      "fresh",
    );
  });

  it("flips direction on the same column and starts a new column fresh", () => {
    expect(nextSort(null, "updated")).toEqual({ key: "updated", direction: "desc" });
    expect(nextSort({ key: "updated", direction: "desc" }, "updated")).toEqual({
      key: "updated",
      direction: "asc",
    });
    expect(nextSort({ key: "updated", direction: "desc" }, "status")).toEqual({
      key: "status",
      direction: "asc",
    });
  });

  it("states membership for one Task without allocating a filtered list", () => {
    expect(matchesTaskFilters(TASKS[3], ACTIVE)).toBe(false);
    expect(matchesTaskFilters(TASKS[3], ALL)).toBe(true);
  });
});
