/**
 * Workspace filter model: perspective, multi-select statuses, and sort.
 *
 * Every rule is a pure projection over Hub facts; nothing infers an outcome.
 */

import { describe, expect, it } from "vitest";

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import { makeSnapshot } from "../test/fixtures";
import { countStatuses } from "./taskIndex";
import {
  ACTIVE_STATUSES,
  EMPTY_STATUSES,
  filterTasks,
  matchesTaskFilters,
  nextSort,
  taskComparator,
  toggleStatus,
  type TaskFilterSelection,
} from "./taskFilters";

const TASKS: readonly SnapshotTaskSummary[] = [
  makeSnapshot("held-1", { title: "Held one", status: "held" }),
  makeSnapshot("queued-1", { title: "Queued one", status: "queued" }),
  makeSnapshot("running", {
    title: "Running build",
    status: "dispatched",
    claimedWorkerId: "5AH1CPQCPSS6EQJX",
  }),
  makeSnapshot("ended", { title: "Ended one", status: "finished", updatedAtMs: 1_000 }),
  makeSnapshot("cancelled", { title: "Cancelled one", status: "cancelled" }),
];

const ALL: TaskFilterSelection = { perspective: "all", statuses: EMPTY_STATUSES };
const ACTIVE: TaskFilterSelection = { perspective: "active", statuses: EMPTY_STATUSES };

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
    };
    expect(ids(filterTasks(TASKS, dispatchedAndHeld))).toEqual(["held-1", "running"]);

    // A terminal status in the set is still excluded by the Active perspective.
    const guarded: TaskFilterSelection = {
      perspective: "active",
      statuses: new Set<TaskStatus>(["finished", "held"]),
    };
    expect(ids(filterTasks(TASKS, guarded))).toEqual(["held-1"]);
  });

  it("reads a group's served state, never as an execution status", () => {
    const groups = [
      makeSnapshot("g-pending", { kind: "coordination", status: "pending" }),
      makeSnapshot("g-active", { kind: "coordination", status: "active" }),
      makeSnapshot("g-finished", { kind: "coordination", status: "finished" }),
    ];
    const all = [...TASKS, ...groups];

    expect(ids(filterTasks(all, ACTIVE))).toEqual(["held-1", "queued-1", "running", "g-pending", "g-active"]);
    const finishedOnly: TaskFilterSelection = { perspective: "all", statuses: new Set<TaskStatus>(["finished"]) };
    expect(ids(filterTasks(all, finishedOnly))).toEqual(["ended"]);
    // Status totals count executions only, like the Hub's.
    expect(countStatuses(all)).toEqual({ draft: 0, held: 1, queued: 1, dispatched: 1, finished: 1, cancelled: 1 });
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
    const byStatus = [...TASKS].sort(taskComparator({ key: "status", direction: "asc" }));
    expect(ids(byStatus)).toEqual(["held-1", "running", "queued-1", "cancelled", "ended"]);

    const withProgress = [
      makeSnapshot("p0", {
        status: "dispatched",
        progressSummary: { resolvedSteps: 0, totalSteps: 4, percentage: 0 },
      }),
      makeSnapshot("p2", {
        status: "dispatched",
        progressSummary: { resolvedSteps: 2, totalSteps: 4, percentage: 50 },
      }),
      makeSnapshot("none", { status: "dispatched" }),
    ];
    expect(
      ids([...withProgress].sort(taskComparator({ key: "progress", direction: "desc" }))),
    ).toEqual(["p2", "p0", "none"]);

    const newest = makeSnapshot("fresh", {
      status: "dispatched",
      updatedAtMs: 1_800_000_000_000,
    });
    expect(
      ids([...TASKS, newest].sort(taskComparator({ key: "updated", direction: "desc" })))[0],
    ).toBe("fresh");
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

  it("separates Active, Recent (unarchived), and All (including archived) perspectives", () => {
    const archived = makeSnapshot("arch-1", {
      status: "finished",
      archivedAtMs: 1_764_087_300_000,
    });
    const recentFinished = makeSnapshot("fin-1", {
      status: "finished",
      archivedAtMs: null,
    });
    const active = makeSnapshot("run-1", {
      status: "dispatched",
      archivedAtMs: null,
    });

    expect(matchesTaskFilters(archived, ACTIVE)).toBe(false);
    expect(matchesTaskFilters(recentFinished, ACTIVE)).toBe(false);
    expect(matchesTaskFilters(active, ACTIVE)).toBe(true);

    const RECENT = { perspective: "recent" as const, statuses: EMPTY_STATUSES };
    expect(matchesTaskFilters(archived, RECENT)).toBe(false);
    expect(matchesTaskFilters(recentFinished, RECENT)).toBe(true);
    expect(matchesTaskFilters(active, RECENT)).toBe(true);

    expect(matchesTaskFilters(archived, ALL)).toBe(true);
    expect(matchesTaskFilters(recentFinished, ALL)).toBe(true);
    expect(matchesTaskFilters(active, ALL)).toBe(true);
  });
});
