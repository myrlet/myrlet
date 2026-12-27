// @vitest-environment node

import { expect, it } from "vitest";
import { makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { indexTasks } from "./taskIndex";

it("keeps missing and self parents at the root and resolves children arriving before a parent", () => {
  const child = makeTaskRecord("c", { task: { parentTaskId: "a" } });
  const orphan = makeSnapshot("b", { parentTaskId: "missing" });
  const self = makeSnapshot("a", { parentTaskId: "a" });
  const index = indexTasks([child, orphan, self]);
  expect(index.roots).toEqual([self, orphan]);
  expect([...index.childrenByParent]).toEqual([["a", [child]]]);
  expect(index.byId.get("c")).toBe(child);
});

it("breaks creation ties by ID unless the caller requests stable input order", () => {
  const b = makeSnapshot("b", { parentTaskId: "root" });
  const a = makeSnapshot("a", { parentTaskId: "root" });
  const root = makeSnapshot("root");
  const tasks = Object.freeze([b, root, a]);
  for (const input of [tasks, [...tasks].reverse()]) {
    expect(indexTasks(input).childrenByParent.get("root")).toEqual([a, b]);
  }
  expect(indexTasks(tasks, () => 0).childrenByParent.get("root")).toEqual([b, a]);
});
