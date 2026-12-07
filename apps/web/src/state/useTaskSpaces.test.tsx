/**
 * Space scoping follows each Task's own `spaceId`, even when a parent and
 * child belong to different Spaces. The catalog also keeps Spaces with no
 * loaded Task visible and selectable.
 */

import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { Space } from "../api/types";
import { makeSnapshot } from "../test/fixtures";
import { useTaskSpaces } from "./useTaskSpaces";

function space(id: string): Space {
  return { id, name: id, createdAtMs: 1, updatedAtMs: 1 };
}

describe("useTaskSpaces", () => {
  it("scopes a mismatched parent and child by each Task's own Space", () => {
    const tasks = [
      makeSnapshot("parent", { spaceId: "general" }),
      makeSnapshot("child", {
        parentTaskId: "parent",
        rootTaskId: "parent",
        depth: 1,
        spaceId: "docs",
      }),
    ];
    const catalog = [space("general"), space("docs"), space("empty")];
    const { result } = renderHook(() => useTaskSpaces(tasks, catalog));

    expect(result.current.spaces.map((entry) => entry.id)).toEqual([
      "docs",
      "empty",
      "general",
    ]);

    act(() => result.current.setSpace("docs"));
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["child"]);

    act(() => result.current.setSpace("general"));
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["parent"]);

    act(() => result.current.setSpace("empty"));
    expect(result.current.scopedTasks).toEqual([]);
  });

  it("falls back to task-derived Spaces while the catalog is unavailable", () => {
    const tasks = [makeSnapshot("task", { spaceId: "ops" })];
    const { result } = renderHook(() => useTaskSpaces(tasks, null));

    expect(result.current.spaces.map((entry) => entry.id)).toEqual(["ops"]);
    expect(result.current.nameBySpaceId.get("ops")).toBe("ops");
  });
});
