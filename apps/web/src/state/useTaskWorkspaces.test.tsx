/**
 * Workspace scoping follows each Task's own `workspaceId`, even when a parent and
 * child belong to different Workspaces. The catalog also keeps Workspaces with no
 * loaded Task visible and selectable.
 */

import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { Workspace } from "../api/types";
import { makeSnapshot } from "../test/fixtures";
import { useTaskWorkspaces } from "./useTaskWorkspaces";

function workspace(id: string): Workspace {
  return { id, name: id, prompt: null, createdAtMs: 1, updatedAtMs: 1 };
}

describe("useTaskWorkspaces", () => {
  it("scopes a mismatched parent and child by each Task's own Workspace", () => {
    const tasks = [
      makeSnapshot("parent", { workspaceId: "general" }),
      makeSnapshot("child", {
        parentTaskId: "parent",
        rootTaskId: "parent",
        depth: 1,
        workspaceId: "docs",
      }),
    ];
    const catalog = [workspace("general"), workspace("docs"), workspace("empty")];
    const { result } = renderHook(() => useTaskWorkspaces(tasks, catalog));

    expect(result.current.workspaces.map((entry) => entry.id)).toEqual([
      "docs",
      "empty",
      "general",
    ]);

    act(() => result.current.setWorkspace("docs"));
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["child"]);

    act(() => result.current.setWorkspace("general"));
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["parent"]);

    act(() => result.current.setWorkspace("empty"));
    expect(result.current.scopedTasks).toEqual([]);
  });

  it("falls back to task-derived Workspaces while the catalog is unavailable", () => {
    const tasks = [makeSnapshot("task", { workspaceId: "ops" })];
    const { result } = renderHook(() => useTaskWorkspaces(tasks, null));

    expect(result.current.workspaces.map((entry) => entry.id)).toEqual(["ops"]);
    expect(result.current.nameByWorkspaceId.get("ops")).toBe("ops");
  });
});
