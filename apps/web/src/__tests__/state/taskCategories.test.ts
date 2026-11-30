import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../../api/types";
import {
  ALL_TASKS,
  buildTaskCategoryModel,
  defaultTaskCategory,
  scopeTasksToCategory,
} from "../../model/taskCategories";
import { useTaskCategories } from "../../state/useTaskCategories";
import { taskSummary } from "../support/fixtures";

function summary(
  overrides: Partial<SnapshotTaskSummary> & { id: string },
): SnapshotTaskSummary {
  return taskSummary(overrides);
}

afterEach(cleanup);

describe("Task category model", () => {
  it("uses the Root Task category for every Task in the tree", () => {
    const tasks = [
      summary({ id: "release", category: "release" }),
      summary({
        id: "docs-child",
        parentTaskId: "release",
        rootTaskId: "release",
        depth: 2,
        category: "docs",
      }),
      summary({ id: "general", category: "general" }),
    ];

    const model = buildTaskCategoryModel(tasks);

    expect(model.effectiveCategoryByTaskId.get("docs-child")).toBe("release");
    expect(model.categories).toEqual([
      { name: "general", taskCount: 1 },
      { name: "release", taskCount: 2 },
    ]);
    expect(
      scopeTasksToCategory(tasks, model.effectiveCategoryByTaskId, "release").map(
        (task) => task.id,
      ),
    ).toEqual(["release", "docs-child"]);
  });

  it("falls back to a Task's own category when its Root is absent from the Snapshot", () => {
    const tasks = [
      summary({
        id: "orphan",
        parentTaskId: "missing-root",
        rootTaskId: "missing-root",
        depth: 2,
        category: "docs",
      }),
    ];

    const model = buildTaskCategoryModel(tasks);

    expect(model.effectiveCategoryByTaskId.get("orphan")).toBe("docs");
    expect(model.categories).toEqual([{ name: "docs", taskCount: 1 }]);
  });

  it("treats the reserved empty scope as every loaded Task", () => {
    const tasks = [
      summary({ id: "general", category: "general" }),
      summary({ id: "release", category: "release" }),
      summary({ id: "orphan", parentTaskId: "missing", rootTaskId: "missing", category: "docs" }),
    ];
    const model = buildTaskCategoryModel(tasks);
    expect(scopeTasksToCategory(tasks, model.effectiveCategoryByTaskId, ALL_TASKS)).toEqual(tasks);
    // A real category still narrows to its own tree.
    expect(
      scopeTasksToCategory(tasks, model.effectiveCategoryByTaskId, "release").map((t) => t.id),
    ).toEqual(["release"]);
    // No category at all is an empty scope, never "everything".
    expect(scopeTasksToCategory(tasks, model.effectiveCategoryByTaskId, null)).toEqual([]);
  });

  it("defaults to general, otherwise the lexically first category, otherwise none", () => {
    const withGeneral = buildTaskCategoryModel([
      summary({ id: "ops", category: "ops" }),
      summary({ id: "general", category: "general" }),
    ]);
    expect(defaultTaskCategory(withGeneral.categories)).toBe("general");

    const withoutGeneral = buildTaskCategoryModel([
      summary({ id: "zeta", category: "zeta" }),
      summary({ id: "alpha", category: "alpha" }),
    ]);
    expect(defaultTaskCategory(withoutGeneral.categories)).toBe("alpha");
    expect(defaultTaskCategory([])).toBeNull();
  });
});

describe("useTaskCategories", () => {
  it("falls back when the selected category disappears and then when the Snapshot empties", () => {
    const general = summary({ id: "general", category: "general" });
    const release = summary({ id: "release", category: "release" });
    const { result, rerender } = renderHook(
      ({ tasks }) => useTaskCategories(tasks),
      { initialProps: { tasks: [general, release] } },
    );

    expect(result.current.currentCategory).toBe("general");
    act(() => result.current.setCategory("release"));
    expect(result.current.currentCategory).toBe("release");
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["release"]);

    rerender({ tasks: [general] });
    expect(result.current.currentCategory).toBe("general");
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["general"]);

    rerender({ tasks: [] });
    expect(result.current.currentCategory).toBeNull();
    expect(result.current.categories).toEqual([]);
    expect(result.current.scopedTasks).toEqual([]);
  });

  it("keeps an explicit All Tasks scope across rerenders, and resets to the default when the Snapshot empties", () => {
    const general = summary({ id: "general", category: "general" });
    const release = summary({ id: "release", category: "release" });
    const { result, rerender } = renderHook(
      ({ tasks }) => useTaskCategories(tasks),
      { initialProps: { tasks: [general, release] } },
    );

    act(() => result.current.setCategory(ALL_TASKS));
    expect(result.current.currentCategory).toBe(ALL_TASKS);
    expect(result.current.scopedTasks.map((task) => task.id)).toEqual(["general", "release"]);

    rerender({ tasks: [general, release] });
    expect(result.current.currentCategory).toBe(ALL_TASKS);

    /* All Tasks survives an empty Snapshot too: "everything I have" is still a
       truthful scope when there is nothing loaded, and the picker states 0. */
    rerender({ tasks: [] });
    expect(result.current.currentCategory).toBe(ALL_TASKS);
    expect(result.current.scopedTasks).toEqual([]);
  });
});
