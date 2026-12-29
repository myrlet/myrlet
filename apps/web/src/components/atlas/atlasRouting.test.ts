// @vitest-environment node

import { expect, it, vi } from "vitest";
import { makeSnapshot } from "../../test/fixtures";
import { computeAtlasEdges, computeConnectedSubgraph, nodeHeightFor } from "../workAtlasLayout";

it("routes each visible dependency once and resolves each status height once per layout", () => {
  const source = makeSnapshot("source", { status: "running" });
  const dependency = { taskId: source.id, condition: "finished" as const };
  const targets = Array.from({ length: 12 }, (_, i) => makeSnapshot(`target-${i}`, {
    dependencies: [dependency, dependency],
  }));
  const tasks = [source, ...targets];
  const positions = new Map(tasks.map((task, i) => [task.id, { x: 0, y: i * 216 }]));
  const heightFor = vi.fn(nodeHeightFor);
  const edges = computeAtlasEdges(tasks, positions, { heightFor });
  expect(edges).toEqual(computeAtlasEdges(tasks, positions));
  expect(edges).toHaveLength(targets.length);
  expect(heightFor).toHaveBeenCalledTimes(2);
  expect(edges[0].sourceY).toBe(165);
  expect(edges[1].sourceY).toBe(80);
  const resized = computeAtlasEdges(tasks, positions, { heightFor: () => 140 });
  expect(resized[0].sourceY).toBe(145);
});

it("walks all descendant levels without including a sibling when focused below the root", () => {
  const tasks = [makeSnapshot("root"), makeSnapshot("a", { parentTaskId: "root" }),
    makeSnapshot("b", { parentTaskId: "root" }), makeSnapshot("c", { parentTaskId: "a" }),
    makeSnapshot("d", { parentTaskId: "c" })];
  const positions = new Map(tasks.map((task, i) => [task.id, { x: i * 400, y: 0 }]));
  const edges = computeAtlasEdges(tasks, positions);
  expect([...computeConnectedSubgraph("root", edges).nodeIds]).toEqual(["root", "a", "b", "c", "d"]);
  expect([...computeConnectedSubgraph("a", edges).nodeIds]).toEqual(["a", "root", "c", "d"]);
});

it("checks tall obstacles above the gap and excludes cards touching either boundary", () => {
  const tasks = [makeSnapshot("source", { status: "running" }),
    makeSnapshot("target", { parentTaskId: "source" })];
  const positions = new Map([
    ["target", { x: 0, y: 400 }],
    ["lower", { x: 0, y: 395 }],
    ["source", { x: 0, y: 0 }],
    ["upper", { x: 0, y: -28 }],
  ]);
  // The fallback card ends exactly at 160 + 4 until it moves down a pixel.
  expect(computeAtlasEdges(tasks, positions)[0].sourceY).toBe(165);
  positions.set("upper", { x: 0, y: -27 });
  expect(computeAtlasEdges(tasks, positions)[0].sourceY).toBe(80);
});

it("splits incoming arrows in source order on the same side of a card", () => {
  const target = makeSnapshot("gate", { dependencies: ["bottom", "top"].map(taskId => ({ taskId, condition: "finished" })) });
  const tasks = [makeSnapshot("top"), makeSnapshot("bottom"), target];
  const positions = new Map([["top", { x: 0, y: 0 }], ["bottom", { x: 0, y: 214 }], ["gate", { x: 384, y: 107 }]]);
  const [bottom, top] = computeAtlasEdges(tasks, positions);
  expect(bottom.targetX).toBe(top.targetX);
  expect(bottom.targetY - top.targetY).toBe(32);
  expect((bottom.targetY + top.targetY) / 2).toBe(107 + nodeHeightFor(target.status) / 2);
  expect(bottom.path.endsWith(`${bottom.targetX} ${bottom.targetY}`)).toBe(true);
});
