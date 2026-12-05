/**
 * List ancestor context under a status narrowing.
 *
 * Matching Tasks and visible rows are different questions. A status filter
 * decides which Tasks *match*; the List still has to show their ancestors so a
 * child does not lose its tree depth or parent.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { makeSnapshot } from "../test/fixtures";
import { useWorkspaceModel } from "./useWorkspaceModel";

afterEach(cleanup);

describe("useWorkspaceModel List projection", () => {
  it("keeps a matching child under its non-matching parent at depths [0, 1]", () => {
    const parent = makeSnapshot("parent", { status: "finished", title: "Parent" });
    const child = makeSnapshot("child", {
      status: "queued",
      title: "Child",
      parentTaskId: "parent",
      rootTaskId: "parent",
      depth: 1,
    });

    const { result } = renderHook(() =>
      useWorkspaceModel({
        tasks: [parent, child],
        workers: [],
        catalog: null,
        selectedTaskId: null,
        clientRef: { current: null },
        connection: "connected",
      }),
    );

    act(() => {
      result.current.toggleStatus("queued");
    });

    const rows = result.current.rows.map((row) => [row.id, row.depth, row.matchesFilter]);
    expect(rows).toEqual([
      ["parent", 0, false],
      ["child", 1, true],
    ]);
    // The narrowed set is still the matching Task only.
    expect(result.current.visibleTasks.map((task) => task.id)).toEqual(["child"]);
  });

  it("keeps the parent visible under the Active perspective", () => {
    const parent = makeSnapshot("parent", { status: "finished", title: "Parent" });
    const child = makeSnapshot("child", {
      status: "dispatched",
      title: "Child",
      parentTaskId: "parent",
      rootTaskId: "parent",
      depth: 1,
    });

    const { result } = renderHook(() =>
      useWorkspaceModel({
        tasks: [parent, child],
        workers: [],
        catalog: null,
        selectedTaskId: null,
        clientRef: { current: null },
        connection: "connected",
      }),
    );

    act(() => {
      result.current.setPerspective("active");
    });

    expect(result.current.rows.map((row) => [row.id, row.depth])).toEqual([
      ["parent", 0],
      ["child", 1],
    ]);
  });
});
