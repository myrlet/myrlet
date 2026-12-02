/**
 * UI-04: relation framing is a request, not a permanent mode.
 *
 * Opening the Inspector frames the selected Task once. A later Snapshot refresh
 * must not re-run that framing over the operator's camera, and a user pan/zoom
 * retires the pending relation frame so a stage resize cannot replay it.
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

function renderGraph(tasks: readonly SnapshotTaskSummary[], controlsRef: MutableRefObject<TaskGraphControls | null>) {
  return render(
    <TaskGraphView
      tasks={tasks}
      allTasks={tasks}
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
  it("keeps an operator pan across a Snapshot refresh", async () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(TASKS, controlsRef);
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage).not.toBeNull();
    stageSize(stage as HTMLElement);
    await settle(20);

    wheel(stage as HTMLElement);
    const panned = transformOf(view.container);
    expect(panned).not.toBe("");

    view.rerender(
      <TaskGraphView
        tasks={TASKS.map((task) => ({ ...task }))}
        allTasks={TASKS.map((task) => ({ ...task }))}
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
