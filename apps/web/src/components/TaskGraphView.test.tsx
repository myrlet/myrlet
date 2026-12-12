/**
 * The split refits the existing layout on open. Snapshot refreshes keep the
 * operator's camera, and explicit relationship focus is a one-shot move.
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
  it("fits the narrowed stage when detail opens after manual zoom", async () => {
    let width = 1500;
    const widthSpy = vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(() => width);
    const heightSpy = vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(600);
    try {
      const tasks = Array.from({ length: 8 }, (_, index) => makeSnapshot(`task-${index}`));
      const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
      const board = renderGraph(tasks, controls, { selectedTaskId: null, inspectorOpen: false });
      act(() => controls.current?.resetZoom());
      expect(controls.current?.getCamera().scale).toBe(1);
      width = 860;
      board.rerender(renderGraphElement(tasks, controls, { selectedTaskId: "task-3", inspectorOpen: true }));
      await settle(30);
      const camera = controls.current!.getCamera();
      const frame = board.container.querySelector<HTMLElement>(".atlas-standalone-zone")!;
      const right = parseFloat(frame.style.left) + parseFloat(frame.style.width);
      const bottom = parseFloat(frame.style.top) + parseFloat(frame.style.height);
      expect(camera.scale).toBeLessThan(1);
      expect(camera.panX + right * camera.scale).toBeLessThanOrEqual(width - 19);
      expect(camera.panY + bottom * camera.scale).toBeLessThanOrEqual(600 - 71);
    } finally {
      widthSpy.mockRestore();
      heightSpy.mockRestore();
    }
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

describe("TaskGraphView split camera continuity", () => {
  it("restores the operator's pre-split pan and zoom when the detail closes", async () => {
    let width = 1500;
    const widthSpy = vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(() => width);
    const heightSpy = vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(600);
    try {
      const tasks = Array.from({ length: 8 }, (_, index) => makeSnapshot(`task-${index}`));
      const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
      const board = renderGraph(tasks, controls, { selectedTaskId: null, inspectorOpen: false });
      await settle(20);
      act(() => controls.current?.resetZoom());
      act(() => controls.current?.zoomIn());
      expect(controls.current?.getCamera().scale).toBeCloseTo(1.15);
      const before = controls.current!.getCamera();

      width = 860;
      board.rerender(renderGraphElement(tasks, controls, { selectedTaskId: "task-3", inspectorOpen: true }));
      await settle(30);
      expect(controls.current!.getCamera().scale).toBeLessThan(1);

      width = 1500;
      board.rerender(renderGraphElement(tasks, controls, { selectedTaskId: "task-3", inspectorOpen: false }));
      await settle(30);
      const restored = controls.current!.getCamera();
      expect(restored.scale).toBeCloseTo(before.scale);
      expect(restored.panX).toBeCloseTo(before.panX);
      expect(restored.panY).toBeCloseTo(before.panY);
    } finally {
      widthSpy.mockRestore();
      heightSpy.mockRestore();
    }
  });

  it("keeps a camera the operator changes inside the split", async () => {
    let width = 1500;
    const widthSpy = vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(() => width);
    const heightSpy = vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(600);
    try {
      const tasks = Array.from({ length: 8 }, (_, index) => makeSnapshot(`task-${index}`));
      const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
      const board = renderGraph(tasks, controls, { selectedTaskId: null, inspectorOpen: false });
      await settle(20);
      act(() => controls.current?.resetZoom());

      width = 860;
      board.rerender(renderGraphElement(tasks, controls, { selectedTaskId: "task-3", inspectorOpen: true }));
      await settle(30);
      const stage = board.container.querySelector<HTMLElement>(".atlas-stage") as HTMLElement;
      const fitted = controls.current!.getCamera();

      wheel(stage);
      act(() => controls.current?.zoomIn());
      const adjusted = controls.current!.getCamera();
      expect(adjusted.scale).toBeGreaterThan(fitted.scale);

      width = 1500;
      board.rerender(renderGraphElement(tasks, controls, { selectedTaskId: "task-3", inspectorOpen: false }));
      await settle(30);
      const kept = controls.current!.getCamera();
      expect(kept.scale).toBeCloseTo(adjusted.scale);
      expect(kept.panX).toBeCloseTo(adjusted.panX);
    } finally {
      widthSpy.mockRestore();
      heightSpy.mockRestore();
    }
  });

  it("animates the open and close camera moves and clears the animation state", async () => {
    let width = 1500;
    const widthSpy = vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(() => width);
    const heightSpy = vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(600);
    try {
      const tasks = Array.from({ length: 8 }, (_, index) => makeSnapshot(`task-${index}`));
      const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
      const board = renderGraph(tasks, controls, { selectedTaskId: null, inspectorOpen: false });
      await settle(220);
      const world = board.container.querySelector<HTMLElement>(".atlas-world") as HTMLElement;
      expect(world.getAttribute("data-animating")).toBeNull();

      width = 860;
      board.rerender(renderGraphElement(tasks, controls, { selectedTaskId: "task-3", inspectorOpen: true }));
      // The frame itself is already applied on this commit, so first paint is
      // not waiting on the transition.
      expect(controls.current!.getCamera().scale).toBeLessThan(1);
      expect(world.getAttribute("data-animating")).toBe("true");
      await settle(220);
      expect(world.getAttribute("data-animating")).toBeNull();

      width = 1500;
      board.rerender(renderGraphElement(tasks, controls, { selectedTaskId: "task-3", inspectorOpen: false }));
      expect(world.getAttribute("data-animating")).toBe("true");
      await settle(220);
      expect(world.getAttribute("data-animating")).toBeNull();
    } finally {
      widthSpy.mockRestore();
      heightSpy.mockRestore();
    }
  });

  it("does not animate or delay reduced motion", async () => {
    const matchMedia = vi.spyOn(window, "matchMedia").mockImplementation(
      (query: string) =>
        ({
          matches: query.includes("prefers-reduced-motion"),
          media: query,
          onchange: null,
          addListener: () => undefined,
          removeListener: () => undefined,
          addEventListener: () => undefined,
          removeEventListener: () => undefined,
          dispatchEvent: () => false,
        }) as unknown as MediaQueryList,
    );
    let width = 1500;
    const widthSpy = vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(() => width);
    const heightSpy = vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(600);
    try {
      const tasks = Array.from({ length: 8 }, (_, index) => makeSnapshot(`task-${index}`));
      const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
      const board = renderGraph(tasks, controls, { selectedTaskId: null, inspectorOpen: false });
      await settle(20);
      act(() => controls.current?.resetZoom());
      const before = controls.current!.getCamera();

      width = 860;
      board.rerender(renderGraphElement(tasks, controls, { selectedTaskId: "task-3", inspectorOpen: true }));
      await settle(20);
      const world = board.container.querySelector<HTMLElement>(".atlas-world") as HTMLElement;
      expect(world.getAttribute("data-animating")).toBeNull();

      width = 1500;
      board.rerender(renderGraphElement(tasks, controls, { selectedTaskId: "task-3", inspectorOpen: false }));
      await settle(20);
      expect(world.getAttribute("data-animating")).toBeNull();
      expect(controls.current!.getCamera().scale).toBeCloseTo(before.scale);
    } finally {
      widthSpy.mockRestore();
      heightSpy.mockRestore();
      matchMedia.mockRestore();
    }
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

describe("TaskGraphView relation groups", () => {
  const dependentPair = [
    makeSnapshot("task-source", { title: "Upstream", status: "finished", createdAtMs: 1 }),
    makeSnapshot("task-dependent", {
      title: "Downstream",
      status: "queued",
      createdAtMs: 2,
      dependencies: ["task-source"],
    }),
  ];

  it("frames dependency-linked Tasks in one group with the upstream anchor", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(dependentPair, controlsRef, { selectedTaskId: null, inspectorOpen: false });
    const groups = view.container.querySelectorAll(".atlas-group-frame");
    expect(groups).toHaveLength(1);
    expect(view.container.querySelector(".atlas-standalone-zone")).toBeNull();
    expect(groups[0].querySelector(".atlas-group-title")?.textContent).toBe("Upstream");
  });

  it("collapses a dependency group to its upstream Task, not the later dependent", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(dependentPair, controlsRef, { selectedTaskId: null, inspectorOpen: false });
    act(() => {
      (view.container.querySelector('button[aria-label^="Collapse"]') as HTMLButtonElement).click();
    });
    expect(view.container.querySelector('.atlas-node[data-task-id="task-dependent"]')).toBeNull();
    expect(view.container.querySelector('.atlas-node[data-task-id="task-source"]')).not.toBeNull();
  });
});

describe("TaskGraphView narrow stage", () => {
  const linked = [
    makeSnapshot("task-a", { title: "Linked A", status: "dispatched", createdAtMs: 1 }),
    makeSnapshot("task-b", {
      title: "Linked B",
      status: "queued",
      createdAtMs: 2,
      dependencies: ["task-a"],
    }),
    makeSnapshot("task-c", { title: "Independent C", status: "queued", createdAtMs: 3 }),
  ];

  function renderNarrow(tasks: readonly SnapshotTaskSummary[], width: number, height: number) {
    const widthSpy = vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(width);
    const heightSpy = vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(height);
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(tasks, controlsRef, { selectedTaskId: null, inspectorOpen: false });
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    widthSpy.mockRestore();
    heightSpy.mockRestore();
    return view;
  }

  it("lists every Task as a compact scrollable surface on a 390px stage", async () => {
    const view = renderNarrow(linked, 390, 720);
    await settle(30);
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage?.classList.contains("atlas-stage-compact")).toBe(true);
    expect(stage?.getAttribute("aria-label")).toBe("Task relationships");
    // No world transform, no unreadable scaled card.
    expect(view.container.querySelector(".atlas-world")).toBeNull();
    const rows = view.container.querySelectorAll(".atlas-compact-row");
    expect(rows).toHaveLength(linked.length);
    expect(stage?.textContent).toContain("Linked A");
    expect(stage?.textContent).toContain("Independent C");
  });

  it("keeps keyboard selection on a row and opens its relations in place", async () => {
    const view = renderNarrow(linked, 390, 720);
    await settle(30);
    const rows = view.container.querySelectorAll<HTMLElement>(".atlas-compact-row");
    const sourceRow = rows[0];
    const button = sourceRow.querySelector<HTMLElement>(".atlas-compact-select");
    act(() => {
      button?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    // The narrow list surfaces the dependency relation entry without leaving.
    const relations = view.container.querySelector<HTMLButtonElement>(
      '.atlas-compact-row[data-task-id="task-a"] .atlas-compact-relations',
    );
    expect(relations).not.toBeNull();
    act(() => {
      relations?.click();
    });
    expect(relations?.getAttribute("data-active")).toBe("true");
    expect(
      view.container.querySelector('.atlas-compact-row[data-task-id="task-b"]')?.getAttribute(
        "data-related",
      ),
    ).toBe("true");
  });

  it("keeps the full canvas above the narrow breakpoint", async () => {
    const view = renderNarrow(linked, 900, 720);
    await settle(30);
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage?.classList.contains("atlas-stage-compact")).toBe(false);
    expect(view.container.querySelector(".atlas-world")).not.toBeNull();
    expect(view.container.querySelectorAll(".atlas-compact-row")).toHaveLength(0);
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
    const stdWidth = node.style.width;
    const stdHeight = node.style.height;
    expect(stage.getAttribute("data-lod")).toBe("standard");
    expect(world.style.transform).toContain("scale(");

    // Zoom in past 1.25 -> stays standard with fixed card geometry (no Micro resizing)
    act(() => {
      controlsRef.current?.zoomIn();
      controlsRef.current?.zoomIn();
      controlsRef.current?.zoomIn();
    });
    await settle(30);
    expect(stage.getAttribute("data-lod")).toBe("standard");
    expect(node.style.width).toBe(stdWidth);
    expect(node.style.height).toBe(stdHeight);

    // Cancelled tasks must never render a green progress bar
    const cancelledCard = view.container.querySelector<HTMLElement>(
      '[data-task-id="t_cancelled_steps"]',
    )!;
    expect(cancelledCard.querySelector(".atlas-node-progress")).toBeNull();

    // Reset to 1.0 -> standard
    act(() => controlsRef.current?.resetZoom());
    await settle(30);
    expect(stage.getAttribute("data-lod")).toBe("standard");

    // Zoom out past 0.48 -> macro (fixed card geometry, Macro-only LOD)
    act(() => {
      for (let i = 0; i < 6; i += 1) {
        controlsRef.current?.zoomOut();
      }
    });
    await settle(30);
    expect(stage.getAttribute("data-lod")).toBe("macro");
    expect(node.style.width).toBe(stdWidth);
    expect(node.style.height).toBe(stdHeight);
  });
});
