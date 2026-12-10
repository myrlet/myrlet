/**
 * Camera stability on the Canvas: opening the Inspector must not recompose the
 * board. Selecting a Task opens detail in place; a later Snapshot refresh keeps
 * the operator's pan; and the explicit relationship focus stays a one-shot that
 * a user gesture retires.
 */

import { act, cleanup, render } from "@testing-library/react";
import type { MutableRefObject } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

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

function nodeXs(container: HTMLElement): number[] {
  return Array.from(container.querySelectorAll<HTMLElement>(".atlas-node")).map((node) => {
    const match = /translate3d\((-?[\d.]+)px/.exec(node.style.transform);
    return match === null ? Number.NaN : Number(match[1]);
  });
}

const PARENT = makeSnapshot("task-root", { title: "Root", status: "dispatched" });
const CHILD = makeSnapshot("task-child", {
  title: "Child",
  status: "queued",
  parentTaskId: "task-root",
  rootTaskId: "task-root",
  depth: 1,
});

describe("TaskGraphView fly-to", () => {
  it("expands a collapsed group before centering its child", async () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph([PARENT, CHILD], controlsRef, {
      selectedTaskId: null,
      inspectorOpen: false,
    });
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage") as HTMLElement;
    stageSize(stage);
    await settle(30);

    act(() => {
      (view.container.querySelector('button[aria-label^="Collapse"]') as HTMLButtonElement).click();
    });
    expect(view.container.querySelector('.atlas-node[data-task-id="task-child"]')).toBeNull();

    const cameraBefore = transformOf(view.container);
    act(() => controlsRef.current?.flyToTask("task-child"));
    await settle(60);

    expect(
      view.container.querySelector('button[aria-label^="Collapse"]'),
    ).not.toBeNull();
    expect(view.container.querySelector('.atlas-node[data-task-id="task-child"]')).not.toBeNull();
    expect(transformOf(view.container)).not.toBe(cameraBefore);
  });

  it("defers a flight until the canvas has usable dimensions and only then consumes it", async () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const onFlightHandled = vi.fn();
    const view = render(
      <TaskGraphView
        tasks={TASKS}
        allTasks={TASKS}
        filterActive={false}
        workers={[]}
        selectedTaskId={null}
        inspectorOpen={false}
        activeStatusLabel={null}
        scopeKey="all"
        flyToTaskId="task-a"
        onFlightHandled={onFlightHandled}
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
    await settle(30);
    // Hidden Board: no geometry, so the one-shot request stays pending.
    expect(onFlightHandled).not.toHaveBeenCalled();

    const stage = view.container.querySelector<HTMLElement>(".atlas-stage") as HTMLElement;
    stageSize(stage);
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    await settle(60);

    expect(onFlightHandled).toHaveBeenCalledTimes(1);
  });
});

describe("TaskGraphView standalone columns", () => {
  it("recomputes the grid for a changed Task count and keeps it across a resize", async () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const many = TASKS.concat(
      Array.from({ length: 10 }, (_value, index) =>
        makeSnapshot(`task-extra-${index}`, { status: "queued", createdAtMs: index + 10 }),
      ),
    );
    const view = renderGraph([TASKS[0]], controlsRef, {
      selectedTaskId: null,
      inspectorOpen: false,
    });
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage") as HTMLElement;
    stageSize(stage);
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    await settle(30);
    expect(new Set(nodeXs(view.container)).size).toBe(1);

    view.rerender(renderGraphElement(many, controlsRef, { selectedTaskId: null, inspectorOpen: false }));
    await settle(30);
    expect(new Set(nodeXs(view.container)).size).toBeGreaterThan(1);

    const beforeResize = nodeXs(view.container).join(",");
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    await settle(30);
    // A pure resize within the same scope must not reshuffle the board.
    expect(nodeXs(view.container).join(",")).toBe(beforeResize);
  });

  it("propagates data-lod and adapts 1:1 screen-space card dimensions across macro, standard, and micro tiers", async () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const tasksWithCancelledSteps: SnapshotTaskSummary[] = [
      ...TASKS,
      makeSnapshot("t_cancelled_steps", {
        title: "Cancelled with reported steps",
        status: "cancelled",
        progressSummary: { resolvedSteps: 6, totalSteps: 6, percentage: 100 },
      }),
    ];
    const view = renderGraph(tasksWithCancelledSteps, controlsRef, {
      selectedTaskId: null,
      inspectorOpen: false,
    });
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage") as HTMLElement;
    stageSize(stage);
    await settle(30);

    const world = view.container.querySelector<HTMLElement>(".atlas-world") as HTMLElement;
    const node = view.container.querySelector<HTMLElement>(".atlas-node")!;
    const stdWidth = Number.parseFloat(node.style.width);
    const stdHeight = Number.parseFloat(node.style.height);
    expect(stage.getAttribute("data-lod")).toBe("standard");
    expect(world.style.transform).not.toContain("scale(");

    // Zoom in past 1.25 -> micro (cards physically expand at 1:1 CSS pixels)
    act(() => {
      controlsRef.current?.zoomIn();
      controlsRef.current?.zoomIn();
      controlsRef.current?.zoomIn();
    });
    await settle(30);
    expect(stage.getAttribute("data-lod")).toBe("micro");
    expect(world.style.transform).not.toContain("scale(");
    expect(Number.parseFloat(node.style.width)).toBeGreaterThan(stdWidth);
    expect(Number.parseFloat(node.style.height)).toBeGreaterThan(stdHeight);

    // Cancelled tasks must never render a green progress bar in Micro
    const cancelledCard = view.container.querySelector<HTMLElement>(
      '[data-task-id="t_cancelled_steps"]',
    )!;
    expect(cancelledCard.querySelector(".atlas-node-progress")).toBeNull();

    // Reset to 1.0 -> standard
    act(() => controlsRef.current?.resetZoom());
    await settle(30);
    expect(stage.getAttribute("data-lod")).toBe("standard");

    // Zoom out past 0.48 -> macro (cards physically compact at 1:1 CSS pixels)
    act(() => {
      for (let i = 0; i < 6; i += 1) {
        controlsRef.current?.zoomOut();
      }
    });
    await settle(30);
    expect(stage.getAttribute("data-lod")).toBe("macro");
    expect(world.style.transform).not.toContain("scale(");
    expect(Number.parseFloat(node.style.width)).toBeLessThan(stdWidth);
    expect(Number.parseFloat(node.style.height)).toBeLessThan(stdHeight);
  });
});
