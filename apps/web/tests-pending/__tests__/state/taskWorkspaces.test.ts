import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary, Workspace } from "../../api/types";
import {
  ALL_TASKS,
  buildTaskWorkspaceModel,
  defaultTaskWorkspace,
  scopeTasksToWorkspace,
} from "../../model/taskWorkspaces";
import { useTaskWorkspaces } from "../../state/useTaskWorkspaces";
import { taskSummary } from "../support/fixtures";

function summary(
  overrides: Partial<SnapshotTaskSummary> & { id: string },
): SnapshotTaskSummary {
  return taskSummary(overrides);
}

function workspace(id: string): Workspace {
  return { id, name: id, prompt: null, createdAtMs: 1, updatedAtMs: 1 };
}

afterEach(cleanup);

describe("Task workspace model", () => {
  it("scopes every Task by its own workspaceId, including mismatched trees", () => {
    const tasks = [
      summary({ id: "release", workspaceId: "release" }),
      summary({
        id: "docs-child",
        parentTaskId: "release",
        rootTaskId: "release",
        depth: 2,
        workspaceId: "docs",
      }),
      summary({ id: "general", workspaceId: "general" }),
    ];

    const model = buildTaskWorkspaceModel(tasks, [workspace("general"), workspace("docs")]);

    expect(model.workspaceIdByTaskId.get("docs-child")).toBe("docs");
    expect(model.workspaces).toEqual([
      { id: "docs", name: "docs", taskCount: 1 },
      { id: "general", name: "general", taskCount: 1 },
      { id: "release", name: "release", taskCount: 1 },
    ]);
    expect(
      scopeTasksToWorkspace(tasks, model.workspaceIdByTaskId, "release").map(
        (task) => task.id,
      ),
    ).toEqual(["release"]);
    expect(
      scopeTasksToWorkspace(tasks, model.workspaceIdByTaskId, "docs").map(
        (task) => task.id,
      ),
    ).toEqual(["docs-child"]);
  });

  it("keeps catalog Workspaces with no loaded Task selectable", () => {
    const tasks = [summary({ id: "task", workspaceId: "ops" })];
    const model = buildTaskWorkspaceModel(tasks, [workspace("general"), workspace("ops")]);

    expect(model.workspaces).toEqual([
      { id: "general", name: "general", taskCount: 0 },
      { id: "ops", name: "ops", taskCount: 1 },
    ]);
    expect(scopeTasksToWorkspace(tasks, model.workspaceIdByTaskId, "general")).toEqual([]);
  });

  it("treats the reserved empty scope as every loaded Task", () => {
    const tasks = [
      summary({ id: "general", workspaceId: "general" }),
      summary({ id: "release", workspaceId: "release" }),
      summary({ id: "orphan", parentTaskId: "missing", rootTaskId: "missing", workspaceId: "docs" }),
    ];
    const model = buildTaskWorkspaceModel(tasks, []);
    expect(scopeTasksToWorkspace(tasks, model.workspaceIdByTaskId, ALL_TASKS)).toEqual(tasks);
    expect(
      scopeTasksToWorkspace(tasks, model.workspaceIdByTaskId, "release").map((t) => t.id),
    ).toEqual(["release"]);
    expect(scopeTasksToWorkspace(tasks, model.workspaceIdByTaskId, null)).toEqual([]);
  });

  it("defaults to general, otherwise the lexically first workspace, otherwise none", () => {
    const withGeneral = buildTaskWorkspaceModel(
      [summary({ id: "ops", workspaceId: "ops" }), summary({ id: "general", workspaceId: "general" })],
      [],
    );
    expect(defaultTaskWorkspace(withGeneral.workspaces)).toBe("general");

    const withoutGeneral = buildTaskWorkspaceModel(
      [summary({ id: "zeta", workspaceId: "zeta" }), summary({ id: "alpha", workspaceId: "alpha" })],
      [],
    );
    expect(defaultTaskWorkspace(withoutGeneral.workspaces)).toBe("alpha");
    expect(defaultTaskWorkspace([])).toBeNull();
  });
});

describe("useTaskWorkspaces", () => {
  it("falls back when the selected workspace disappears and then when the Snapshot empties", () => {
    const general = summary({ id: "general", workspaceId: "general" });
    const release = summary({ id: "release", workspaceId: "release" });
    const { result, rerender } = renderHook(
      ({ tasks }) => useTaskWorkspaces(tasks, null),
      { initialProps: { tasks: [general, release] } },
    );

    expect(result.current.currentWorkspace).toBe(ALL_TASKS);
    act(() => result.current.setWorkspace("release"));
    expect(result.current.currentWorkspace).toBe("release");
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["release"]);

    rerender({ tasks: [general] });
    expect(result.current.currentWorkspace).toBe("general");
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["general"]);

    rerender({ tasks: [] });
    expect(result.current.currentWorkspace).toBeNull();
    expect(result.current.workspaces).toEqual([]);
    expect(result.current.scopedTasks).toEqual([]);
  });

  it("keeps an explicit All Tasks scope across rerenders, and resets to the default when the Snapshot empties", () => {
    const general = summary({ id: "general", workspaceId: "general" });
    const release = summary({ id: "release", workspaceId: "release" });
    const { result, rerender } = renderHook(
      ({ tasks }) => useTaskWorkspaces(tasks, null),
      { initialProps: { tasks: [general, release] } },
    );

    act(() => result.current.setWorkspace(ALL_TASKS));
    expect(result.current.currentWorkspace).toBe(ALL_TASKS);
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["general", "release"]);

    rerender({ tasks: [general, release] });
    expect(result.current.currentWorkspace).toBe(ALL_TASKS);

    /* All Tasks survives an empty Snapshot too: "everything I have" is still a
       truthful scope when there is nothing loaded, and the picker states 0. */
    rerender({ tasks: [] });
    expect(result.current.currentWorkspace).toBe(ALL_TASKS);
    expect(result.current.scopedTasks).toEqual([]);
  });
});
