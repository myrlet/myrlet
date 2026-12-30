/**
 * Camera gestures update only the world transform. Pan and zoom inside one
 * density band must not rebuild card or edge layer rendering.
 */

import { act, fireEvent, render } from "@testing-library/react";
import type { MutableRefObject } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { SnapshotTaskSummary } from "../api/types";
import { setupAtlas, settleCamera, stageSize, transformOf, wheel } from "../test/atlas";
import { makeSnapshot } from "../test/fixtures";
import type { TaskGraphControls } from "./TaskGraphView";

const layerRenders = vi.hoisted(() => ({ cards: 0, edges: 0 }));

vi.mock("./atlas/AtlasCardLayer", async () => {
  const actual = await vi.importActual<typeof import("./atlas/AtlasCardLayer")>(
    "./atlas/AtlasCardLayer",
  );
  const React = await import("react");
  const Tracked = React.memo(function TrackedCardLayer(
    props: Parameters<typeof actual.AtlasCardLayer>[0],
  ) {
    layerRenders.cards += 1;
    return React.createElement(actual.AtlasCardLayer, props);
  });
  return { ...actual, AtlasCardLayer: Tracked };
});

vi.mock("./atlas/AtlasEdges", async () => {
  const actual = await vi.importActual<typeof import("./atlas/AtlasEdges")>(
    "./atlas/AtlasEdges",
  );
  const React = await import("react");
  const Tracked = React.memo(function TrackedEdgeLayer(
    props: Parameters<typeof actual.AtlasEdgeLayer>[0],
  ) {
    layerRenders.edges += 1;
    return React.createElement(actual.AtlasEdgeLayer, props);
  });
  return { ...actual, AtlasEdgeLayer: Tracked };
});

import { TaskGraphView } from "./TaskGraphView";

beforeEach(setupAtlas);

const NOOP = (): void => undefined;

describe("TaskGraphView camera rendering", () => {
  it("keeps card and edge layers stable across pan and zoom at 50 tasks", () => {
    const tasks: SnapshotTaskSummary[] = [
      makeSnapshot("task-root", { title: "Root", status: "running", createdAtMs: 1 }),
      makeSnapshot("task-child", {
        title: "Child",
        status: "queued",
        parentTaskId: "task-root",
        rootTaskId: "task-root",
        depth: 1,
        createdAtMs: 2,
      }),
      ...Array.from({ length: 48 }, (_, index) =>
        makeSnapshot(`task-${index}`, { title: `Task ${index}`, status: "queued", createdAtMs: index + 3 }),
      ),
    ];
    const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = render(
      <TaskGraphView
        tasks={tasks}
        allTasks={tasks}
        filterActive={false}
        workers={[]}
        activeStatusLabel={null}
        scopeKey="camera-performance"
        onClearFilter={NOOP}
        onSelectTask={NOOP}
        onClearSelection={NOOP}
        controlsRef={controls}
      />,
    );
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage")!;
    stageSize(stage);
    settleCamera();
    act(() => controls.current?.resetZoom());
    settleCamera();
    expect(view.container.querySelectorAll(".atlas-node")).toHaveLength(50);
    expect(view.container.querySelectorAll(".atlas-edge")).toHaveLength(1);

    const before = transformOf(view.container);
    layerRenders.cards = 0;
    layerRenders.edges = 0;

    // Wheel pan, horizontal pan, and zoom changes that stay within the 55–115% band.
    wheel(stage, { deltaY: 6 });
    wheel(stage, { deltaX: -4, deltaY: 3 });
    wheel(stage, { deltaY: 1, ctrlKey: true });
    wheel(stage, { deltaY: -1, ctrlKey: true });

    expect(transformOf(view.container)).not.toBe(before);
    expect(layerRenders.cards).toBe(0);
    expect(layerRenders.edges).toBe(0);

    // Entering and leaving pointer capture must not invalidate every card.
    const panned = transformOf(view.container);
    stage.setPointerCapture = vi.fn();
    stage.hasPointerCapture = () => false;
    const pointer = (type: string, clientX: number) =>
      fireEvent(stage, Object.assign(new MouseEvent(type, { bubbles: true, clientX }), { pointerId: 1 }));
    pointer("pointerdown", 200);
    pointer("pointermove", 240);
    const card = stage.querySelector('[data-task-id="task-root"]')!;
    fireEvent.pointerEnter(card);
    act(() => vi.advanceTimersByTime(100));
    pointer("pointerup", 240);
    expect(transformOf(view.container)).not.toBe(panned);
    expect(layerRenders.cards).toBe(0);
    expect(layerRenders.edges).toBe(0);
    fireEvent.pointerEnter(card);
    act(() => vi.advanceTimersByTime(100));
    expect(card.getAttribute("data-hovered")).toBe("true");
  });
});

it("skips the large-board card layer until the visible node set actually changes", () => {
  const tasks = Array.from({ length: 240 }, (_, i) => makeSnapshot(`sample-${i}`));
  const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
  const view = render(<TaskGraphView tasks={tasks} allTasks={tasks} workers={[]} filterActive={false}
    activeStatusLabel={null} scopeKey="large" onClearFilter={NOOP} onSelectTask={NOOP}
    onClearSelection={NOOP} controlsRef={controls} />);
  const stage = view.container.querySelector<HTMLElement>(".atlas-stage")!;
  stageSize(stage);
  act(() => window.dispatchEvent(new Event("resize")));
  settleCamera();
  act(() => controls.current?.resetZoom());
  settleCamera();
  const visible = () => Array.from(stage.querySelectorAll<HTMLElement>(".atlas-node"), n => n.dataset.taskId);
  const initial = visible();
  expect(initial.length).toBeGreaterThan(0);
  expect(initial.length).toBeLessThan(tasks.length);
  layerRenders.cards = 0;
  const before = transformOf(view.container);
  wheel(stage, { deltaY: 1 });
  expect(transformOf(view.container)).not.toBe(before);
  expect(visible()).toEqual(initial);
  expect(layerRenders.cards).toBe(0);
  wheel(stage, { deltaY: 1600 });
  expect(visible()).not.toEqual(initial);
  expect(layerRenders.cards).toBeGreaterThan(0);
});
