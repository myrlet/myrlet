/**
 * Camera stability on the Canvas: opening the Inspector must not recompose the
 * board. Selecting a Task opens detail in place; a later Snapshot refresh keeps
 * the operator's pan; and the explicit relationship focus stays a one-shot that
 * a user gesture retires.
 */

import { act, cleanup, render } from "@testing-library/react";
import type { MutableRefObject } from "react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../api/types";
import { makeSnapshot } from "../test/fixtures";
import { TaskGraphView } from "./TaskGraphView";
import type { TaskGraphControls } from "./TaskGraphView";

afterEach(cleanup);

const NOOP = (): void => undefined;

const TASKS = [
  makeSnapshot("task-a", { title: "Task A", status: "dispatched" }),
  makeSnapshot("task-b", { title: "Task B", status: "dispatched" }),
];

function stageSize(stage: HTMLElement): void {
  Object.defineProperty(stage, "clientWidth", { configurable: true, value: 1200 });
  Object.defineProperty(stage, "clientHeight", { configurable: true, value: 800 });
}

async function settle(milliseconds: number): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, milliseconds));
  });
}

function renderGraph(
  tasks: readonly SnapshotTaskSummary[],
  controlsRef: MutableRefObject<TaskGraphControls | null>,
  overrides: { selectedTaskId?: string | null; inspectorOpen?: boolean } = {},
) {
  return render(renderGraphElement(tasks, controlsRef, overrides));
}

function renderGraphElement(
  tasks: readonly SnapshotTaskSummary[],
  controlsRef: MutableRefObject<TaskGraphControls | null>,
  { selectedTaskId = "task-a", inspectorOpen = true }: { selectedTaskId?: string | null; inspectorOpen?: boolean } = {},
) {
  return (
    <TaskGraphView
      tasks={tasks}
      allTasks={tasks}
      filterMode="dim"
      filterActive={false}
      workers={[]}
      selectedTaskId={selectedTaskId}
      inspectorOpen={inspectorOpen}
      activeStatusLabel={null}
      scopeKey="all"
      onToggleInspector={NOOP}
      onClearFilter={NOOP}
      onFit={NOOP}
      onArrange={NOOP}
      onRestore={NOOP}
      onSelectTask={NOOP}
      onClearSelection={NOOP}
      onBoardMetaChange={NOOP}
      controlsRef={controlsRef}
      taskContextById={new Map()}
    />
  );
}

function transformOf(container: HTMLElement): string {
  const world = container.querySelector<HTMLElement>(".atlas-world");
  return world?.style.transform ?? "";
}

function wheel(stage: HTMLElement): void {
  act(() => {
    stage.dispatchEvent(
      new WheelEvent("wheel", { deltaY: 120, bubbles: true, cancelable: true }),
    );
  });
}

describe("TaskGraphView relation framing", () => {
  it("opens detail in place without changing the camera zoom", async () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const closed = renderGraph(TASKS, controlsRef, { selectedTaskId: null, inspectorOpen: false });
    const stage = closed.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage).not.toBeNull();
    stageSize(stage as HTMLElement);
    await settle(30);
    const cameraBefore = transformOf(closed.container);

    closed.rerender(renderGraphElement(TASKS, controlsRef, { selectedTaskId: "task-a", inspectorOpen: true }));
    await settle(60);

    /* Selecting a Task must not move or zoom the board: the same camera that
       shows the overview still shows the selected card's neighbours. */
    expect(transformOf(closed.container)).toBe(cameraBefore);
    const card = closed.container.querySelector<HTMLElement>('.atlas-node[data-task-id="task-a"]');
    expect(card?.getAttribute("data-selected")).toBe("true");
  });

  it("keeps the card, its position and the operator pan when the selected task finishes", async () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(TASKS, controlsRef);
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage).not.toBeNull();
    stageSize(stage as HTMLElement);
    await settle(20);

    wheel(stage as HTMLElement);
    const panned = transformOf(view.container);
    expect(panned).not.toBe("");

    const card = view.container.querySelector<HTMLElement>('.atlas-node[data-task-id="task-a"]');
    expect(card).not.toBeNull();
    const placement = card?.style.transform;
    const ended = TASKS.map((task) => task.id === "task-a" ? { ...task, status: "finished" as const } : task);
    view.rerender(
      <TaskGraphView
        tasks={ended}
        allTasks={ended}
        filterMode="dim"
        filterActive={false}
        workers={[]}
        selectedTaskId="task-a"
        inspectorOpen
        activeStatusLabel={null}
        scopeKey="all"
        onToggleInspector={NOOP}
        onClearFilter={NOOP}
        onFit={NOOP}
        onArrange={NOOP}
        onRestore={NOOP}
        onSelectTask={NOOP}
        onClearSelection={NOOP}
        onBoardMetaChange={NOOP}
        controlsRef={controlsRef}
        taskContextById={new Map()}
      />,
    );
    await settle(40);

    expect(transformOf(view.container)).toBe(panned);
    expect(card?.isConnected).toBe(true);
    expect(card?.getAttribute("data-status")).toBe("finished");
    expect(card?.style.transform).toBe(placement);
  });

  it("does not replay relation framing after a user gesture and resize", async () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(TASKS, controlsRef);
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage).not.toBeNull();
    stageSize(stage as HTMLElement);
    // Let the viewport observe the stage size before the explicit framing.
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    await settle(30);

    act(() => controlsRef.current?.focusRelations("task-b"));
    wheel(stage as HTMLElement);
    const panned = transformOf(view.container);

    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    await settle(140);

    expect(transformOf(view.container)).toBe(panned);
  });
});
