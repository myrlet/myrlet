// @vitest-environment node

import { expect, it } from "vitest";
import { makeSnapshot, makeSpace } from "../test/fixtures";
import { ALL_TASKS, buildTaskSpaceModel, defaultTaskSpace, scopeTasksToSpace } from "./taskSpaces";

it("keeps an absent scope distinct from All Tasks and returns a separate list", () => {
  expect(defaultTaskSpace([])).toBeNull();
  const tasks = [makeSnapshot("a"), makeSnapshot("b")];
  const { spaceIdByTaskId } = buildTaskSpaceModel(tasks, []);
  expect(scopeTasksToSpace(tasks, spaceIdByTaskId, null)).toEqual([]);
  const all = scopeTasksToSpace(tasks, spaceIdByTaskId, ALL_TASKS);
  expect(all).toEqual(tasks);
  expect(all).not.toBe(tasks);
});

it("counts by ID rather than label and keeps catalog-only and task-only Spaces", () => {
  const tasks = [
    makeSnapshot("b", { spaceId: "ops" }),
    makeSnapshot("a", { spaceId: "ops" }),
    makeSnapshot("c", { spaceId: "docs" }),
  ];
  const catalog = [makeSpace("ops", "Team"), makeSpace("audit", "Team")];
  const model = buildTaskSpaceModel(tasks, catalog);
  expect(model.spaces).toEqual([
    { id: "audit", name: "Team", taskCount: 0 },
    { id: "docs", name: "docs", taskCount: 1 },
    { id: "ops", name: "Team", taskCount: 2 },
  ]);
  expect(scopeTasksToSpace(tasks, model.spaceIdByTaskId, "ops")).toEqual(tasks.slice(0, 2));
  expect(defaultTaskSpace(model.spaces)).toBe("audit");
  const home = buildTaskSpaceModel(tasks, [...catalog, makeSpace("general", "Renamed")]);
  expect(defaultTaskSpace(home.spaces)).toBe("general");
});
