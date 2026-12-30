import { useWorkspaceStore } from "../state/useWorkspaceStore";
import { act, fireEvent, render } from "@testing-library/react";
import type { MutableRefObject } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { RoundStats, SnapshotTaskSummary } from "../api/types";
import { setupAtlas, settleCamera, stageSize, transformOf, wheel } from "../test/atlas";
import { emptyRoundStats, makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { HubClient } from "../api/client";
import { buildTaskRelationIndex } from "../model/taskRelations";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import { TaskGraphView } from "./TaskGraphView";
import type { TaskGraphControls } from "./TaskGraphView";

beforeEach(setupAtlas);

const NOOP = (): void => undefined;

/** Derived Round statistics with a reported step count. */
function rounds(completedSteps: number, knownSteps: number): RoundStats {
  return emptyRoundStats({ observed: 1, settled: 1, completedSteps, knownSteps });
}

const TASKS = [
  makeSnapshot("task-a", { title: "Task A", status: "running" }),
  makeSnapshot("task-b", { title: "Task B", status: "running" }),
];

function renderGraph(
  tasks: readonly SnapshotTaskSummary[],
  controlsRef: MutableRefObject<TaskGraphControls | null>,
  overrides: { selectedTaskId?: string | null } = {},
) {
  return render(renderGraphElement(tasks, controlsRef, overrides));
}

function renderGraphElement(
  tasks: readonly SnapshotTaskSummary[],
  controlsRef: MutableRefObject<TaskGraphControls | null>,
  { selectedTaskId = "task-a" }: { selectedTaskId?: string | null } = {},
) {
  act(() => useWorkspaceStore.setState({ locatedTaskId: selectedTaskId }));
  return (
    <TaskGraphView
      tasks={tasks}
      allTasks={tasks}
      filterActive={false}
      workers={[]}
      activeStatusLabel={null}
      scopeKey="all"
      onClearFilter={NOOP}
      onSelectTask={NOOP}
      onClearSelection={NOOP}
      controlsRef={controlsRef}
    />
  );
}

describe("TaskGraphView relation framing", () => {
  it("exposes the camera tools directly and restores focus after closing the map", () => {
    const view = renderGraph(TASKS, { current: null }, { selectedTaskId: null });
    const toolbar = view.getByRole("toolbar", { name: "Dependency graph controls" });
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage")!;
    stageSize(stage);
    fireEvent.resize(window);
    const map = view.getByRole("button", { name: "Minimap" });
    expect(map.getAttribute("aria-disabled")).toBe("true");
    wheel(stage, { deltaX: 600 });
    expect(map.hasAttribute("aria-disabled")).toBe(false);
    expect(toolbar.querySelectorAll("button")).toHaveLength(7);
    fireEvent.click(view.getByRole("button", { name: "More canvas tools" }));
    expect(view.getByRole("button", { name: "Arrange tasks" }).hasAttribute("aria-disabled")).toBe(false);
    expect(view.getByRole("button", { name: "Related nodes" }).getAttribute("aria-disabled")).toBe("true");
    expect(toolbar.querySelectorAll("button")).toHaveLength(11);
    fireEvent.keyDown(map, { key: "Home" });
    expect(document.activeElement).toBe(view.getByRole("button", { name: "Zoom out" }));
    fireEvent.keyDown(view.getByRole("group", { name: "More canvas tools" }), { key: "Escape" });
    expect(view.queryByRole("group", { name: "More canvas tools" })).toBeNull();
    expect(document.activeElement).toBe(view.getByRole("button", { name: "More canvas tools" }));
    fireEvent.click(view.getByRole("button", { name: "More canvas tools" }));
    fireEvent.click(map);
    expect(map.getAttribute("aria-pressed")).toBe("true");
    fireEvent.keyDown(view.getByRole("button", { name: "Dependency graph map" }), { key: "Escape" });
    expect(map.getAttribute("aria-pressed")).toBe("false");
    expect(document.activeElement).toBe(map);
  });

  it("tiles in the measured stage, resizes, and restores the collapsed topology and its offsets", () => {
    const tasks = [PARENT, CHILD, ...Array.from({ length: 6 }, (_, n) => makeSnapshot(`independent-${n}`))];
    const storageKey = "test.tile.positions";
    const saved = JSON.stringify({ [PARENT.id]: { x: 24, y: 36 } });
    localStorage.setItem(storageKey, saved);
    try {
      const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
      const view = render(<TaskGraphView tasks={tasks} allTasks={tasks} filterActive={false} workers={[]}
        activeStatusLabel={null} scopeKey="all" storageKey={storageKey} onClearFilter={NOOP} onSelectTask={NOOP}
        onClearSelection={NOOP} controlsRef={controls} />);
      const stage = view.container.querySelector<HTMLElement>(".atlas-stage")!;
      stageSize(stage);
      fireEvent(window, new Event("resize"));
      fireEvent.click(view.getByRole("button", { name: /^Collapse/ }));
      const parent = view.container.querySelector<HTMLElement>('[data-task-id="task-root"]')!;
      const position = parent.style.transform;
      fireEvent.click(view.getByRole("button", { name: "More canvas tools" }));
      const toggle = view.getByRole("button", { name: "Tile tasks" });
      fireEvent.click(toggle);
      expect(toggle.getAttribute("aria-pressed")).toBe("true");
      expect(view.container.querySelectorAll(".atlas-node")).toHaveLength(8);
      expect(view.container.querySelector(".atlas-edge")).toBeNull();
      expect(parent.style.height).toBe("228px");
      Object.defineProperty(stage, "clientWidth", { configurable: true, value: 1440 });
      fireEvent(window, new Event("resize"));
      expect(parent.style.width).toBe("338px");
      expect(parent.style.height).toBe("351px");
      expect(parent.dataset.density).toBe("expanded");
      act(() => controls.current!.flyToTask(PARENT.id));
      const camera = controls.current!.getCamera();
      const [x, y] = parent.style.transform.match(/-?[0-9.]+(?=px)/g)!.map(Number);
      expect(camera.panX + (x + 169) * camera.scale).toBeCloseTo(720);
      expect(camera.panY + (y + 175.5) * camera.scale).toBeCloseTo(400);
      fireEvent.click(view.getByRole("button", { name: "Arrange tasks" }));
      fireEvent.click(toggle);
      expect(toggle.getAttribute("aria-pressed")).toBe("false");
      expect(parent.style.transform).toBe(position);
      expect(view.container.querySelector('[data-task-id="task-child"]')).toBeNull();
      expect(localStorage.getItem(storageKey)).toBe(saved);
    } finally {
      localStorage.removeItem(storageKey);
    }
  });

  it("keeps the same viewport when a task is selected or dismissed", () => {
    const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
    const board = renderGraph(TASKS, controls, { selectedTaskId: null });
    const stage = board.container.querySelector<HTMLElement>(".atlas-stage")!;
    stageSize(stage);
    settleCamera();
    wheel(stage);
    const camera = controls.current!.getCamera();
    for (const selectedTaskId of ["task-b", "task-a", null]) {
      board.rerender(renderGraphElement(TASKS, controls, { selectedTaskId }));
      expect(controls.current!.getCamera()).toEqual(camera);
    }
  });

  it("keeps the card, its position and the operator pan when the selected task finishes", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(TASKS, controlsRef);
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage).not.toBeNull();
    stageSize(stage as HTMLElement);
    settleCamera();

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
        activeStatusLabel={null}
        scopeKey="all"
        onClearFilter={NOOP}
        onSelectTask={NOOP}
        onClearSelection={NOOP}
        controlsRef={controlsRef}
      />,
    );
    settleCamera();

    expect(transformOf(view.container)).toBe(panned);
    expect(card?.isConnected).toBe(true);
    expect(card?.getAttribute("data-status")).toBe("finished");
    expect(card?.style.transform).toBe(placement);
  });

  it("keeps the reading frame on short stages until Fit is explicitly requested", () => {
    const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
    const board = Array.from({ length: 16 }, (_, i) => makeSnapshot(`task-${i}`, { status: "running" }));
    const view = renderGraph(board, controls, { selectedTaskId: null });
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage")!;
    stageSize(stage);
    const resize = (height: number) => {
      Object.defineProperty(stage, "clientHeight", { configurable: true, value: height });
      act(() => { window.dispatchEvent(new Event("resize")); });
    };
    resize(560);
    expect(controls.current!.getCamera().scale).toBe(.85);
    resize(390);
    expect(controls.current!.getCamera().scale).toBe(.85);
    act(() => controls.current!.fit());
    const overview = controls.current!.getCamera().scale;
    expect(overview).toBeLessThan(.75);
    resize(330);
    expect(controls.current!.getCamera().scale).toBeLessThan(overview);
  });

  it("does not replay relation framing after a user gesture and resize", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(TASKS, controlsRef);
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage).not.toBeNull();
    stageSize(stage as HTMLElement);
    // Let the viewport observe the stage size before the explicit framing.
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    settleCamera();

    act(() => controlsRef.current?.focusRelations("task-b"));
    wheel(stage as HTMLElement);
    const panned = transformOf(view.container);

    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    settleCamera();

    expect(transformOf(view.container)).toBe(panned);
  });
});

function nodeXs(container: HTMLElement): number[] {
  return Array.from(container.querySelectorAll<HTMLElement>(".atlas-node")).map((node) => {
    const match = /translate3d\((-?[\d.]+)px/.exec(node.style.transform);
    return match === null ? Number.NaN : Number(match[1]);
  });
}

const PARENT = makeSnapshot("task-root", { title: "Root", status: "running" });
const CHILD = makeSnapshot("task-child", {
  title: "Child",
  status: "queued",
  parentTaskId: "task-root",
  rootTaskId: "task-root",
  depth: 1,
});

describe("TaskGraphView fly-to", () => {
  it("centers the chosen card at reading zoom without selecting or dragging it", () => {
    const controls = { current: null } as MutableRefObject<TaskGraphControls | null>;
    const onSelectTask = vi.fn();
    const view = render(<TaskGraphView tasks={TASKS} allTasks={TASKS} workers={[]} filterActive={false}
      scopeKey="all" controlsRef={controls} activeStatusLabel={null} onSelectTask={onSelectTask}
      onClearSelection={NOOP} onClearFilter={NOOP} />);
    stageSize(view.container.querySelector<HTMLElement>(".atlas-stage")!);
    const node = view.container.querySelector<HTMLElement>('.atlas-node[data-task-id="task-b"]')!;
    const [x,y] = node.style.transform.match(/-?[0-9.]+(?=px)/g)!.map(Number);
    act(() => node.querySelector<HTMLButtonElement>(".triage-zoom")!.click());
    const camera = controls.current!.getCamera();
    expect(node.dataset.density).toBe("expanded");
    expect(camera.panX + (x + parseFloat(node.style.width) / 2) * camera.scale).toBeCloseTo(600);
    expect(camera.panY + (y + parseFloat(node.style.height) / 2) * camera.scale).toBeCloseTo(400);
    const restore = node.querySelector<HTMLButtonElement>('.triage-zoom')!;
    expect(restore.getAttribute("aria-label")).toBe("Fit overview");
    act(() => restore.click());
    expect(controls.current!.getCamera().scale).toBeLessThanOrEqual(1);
    expect(onSelectTask).not.toHaveBeenCalled();
  });

  it("expands a collapsed group before centering its child", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph([PARENT, CHILD], controlsRef, {
      selectedTaskId: null,
    });
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage") as HTMLElement;
    stageSize(stage);
    settleCamera();

    act(() => {
      (view.container.querySelector('button[aria-label^="Collapse"]') as HTMLButtonElement).click();
    });
    expect(view.container.querySelector('.atlas-node[data-task-id="task-child"]')).toBeNull();

    const cameraBefore = transformOf(view.container);
    act(() => controlsRef.current?.flyToTask("task-child"));
    settleCamera();

    expect(
      view.container.querySelector('button[aria-label^="Collapse"]'),
    ).not.toBeNull();
    expect(view.container.querySelector('.atlas-node[data-task-id="task-child"]')).not.toBeNull();
    expect(transformOf(view.container)).not.toBe(cameraBefore);
  });

  it("defers a flight until the canvas has usable dimensions and only then consumes it", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const onFlightHandled = vi.fn();
    const view = render(
      <TaskGraphView
        tasks={TASKS}
        allTasks={TASKS}
        filterActive={false}
        workers={[]}
        activeStatusLabel={null}
        scopeKey="all"
        flyToTaskId="task-a"
        onFlightHandled={onFlightHandled}
        onClearFilter={NOOP}
        onSelectTask={NOOP}
        onClearSelection={NOOP}
        controlsRef={controlsRef}
      />,
    );
    settleCamera();
    // Hidden Board: no geometry, so the one-shot request stays pending.
    expect(onFlightHandled).not.toHaveBeenCalled();

    const stage = view.container.querySelector<HTMLElement>(".atlas-stage") as HTMLElement;
    stageSize(stage);
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    settleCamera();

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
      dependencies: [{ taskId: "task-source", condition: "finished" as const }],
    }),
  ];

  it("keeps a fully ended canvas navigable and opens it for a finder flight", () => {
    const controls = { current: null } as MutableRefObject<TaskGraphControls | null>;
    const ended = [dependentPair[0], makeSnapshot("task-dependent", { ...dependentPair[1], status: "cancelled" })];
    const view = renderGraph(ended, controls, { selectedTaskId: null });
    stageSize(view.container.querySelector<HTMLElement>(".atlas-stage")!);
    fireEvent(window, new Event("resize"));
    const toggle = view.getByRole("button", { name: "Expand Upstream" });
    expect(toggle.getAttribute("aria-description")).toBe("1 finished · 1 cancelled");
    expect(toggle.querySelectorAll(".chain-dots i")).toHaveLength(2);
    expect(view.container.querySelectorAll(".atlas-node")).toHaveLength(0);
    fireEvent.click(toggle);
    expect(view.container.querySelectorAll(".atlas-node")).toHaveLength(2);
    fireEvent.click(toggle);
    expect(view.container.querySelectorAll(".atlas-node")).toHaveLength(0);
    act(() => controls.current!.flyToTask("task-dependent"));
    settleCamera();
    expect(view.container.querySelectorAll(".atlas-node")).toHaveLength(2);
    expect(view.container.querySelectorAll(".atlas-edge")).toHaveLength(1);
  });

  it("keeps independent cards in place across live updates until the operator arranges them", () => {
    const controls = { current: null } as MutableRefObject<TaskGraphControls | null>;
    const initial = [makeSnapshot("a", { status: "idle", createdAtMs: 1 }), makeSnapshot("b", { status: "running", createdAtMs: 2 })];
    const view = renderGraph(initial, controls, { selectedTaskId: null });
    stageSize(view.container.querySelector<HTMLElement>(".atlas-stage")!);
    fireEvent(window, new Event("resize"));
    const cards = () => [...view.container.querySelectorAll<HTMLElement>(".atlas-node")].map(node => [node.dataset.taskId, node.style.transform]);
    const before = cards();
    expect(before.map(([id]) => id)).toEqual(["b", "a"]);
    view.rerender(renderGraphElement([makeSnapshot("a", { status: "running" }), makeSnapshot("b", { status: "idle" })], controls));
    expect(cards()).toEqual(before);
    fireEvent.click(view.getByRole("button", { name: "More canvas tools" }));
    fireEvent.click(view.getByRole("button", { name: "Arrange tasks" }));
    expect(cards().map(([id]) => id)).toEqual(["a", "b"]);
  });

  it("resets manual offsets only for the arranged set", () => {
    const storageKey = "test.arrange.positions";
    const elsewhere = { x: 40, y: 12 };
    localStorage.setItem(storageKey, JSON.stringify({ elsewhere, "task-a": { x: 32, y: 40 } }));
    try {
      const view = render(<TaskGraphView tasks={TASKS} allTasks={TASKS} filterActive={false} workers={[]}
        activeStatusLabel={null} scopeKey="all" storageKey={storageKey} onClearFilter={NOOP} onSelectTask={NOOP}
        onClearSelection={NOOP} controlsRef={{ current: null }} />);
      fireEvent.click(view.getByRole("button", { name: "More canvas tools" }));
      fireEvent.click(view.getByRole("button", { name: "Arrange tasks" }));
      expect(JSON.parse(localStorage.getItem(storageKey)!)).toEqual({ elsewhere });
    } finally {
      localStorage.removeItem(storageKey);
    }
  });

  it("frames dependency-linked Tasks in one group with the upstream anchor", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(dependentPair, controlsRef, { selectedTaskId: null });
    const groups = view.container.querySelectorAll(".atlas-group-frame");
    expect(groups).toHaveLength(1);
    expect(view.container.querySelector(".atlas-standalone-zone")).toBeNull();
    expect(groups[0].querySelector(".atlas-group-title")?.textContent).toBe("Upstream");
  });

  it("collapses a dependency group to its upstream Task, not the later dependent", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const view = renderGraph(dependentPair, controlsRef, { selectedTaskId: null });
    act(() => {
      (view.container.querySelector('button[aria-label^="Collapse"]') as HTMLButtonElement).click();
    });
    expect(view.container.querySelector('.atlas-node[data-task-id="task-dependent"]')).toBeNull();
    expect(view.container.querySelector('.atlas-node[data-task-id="task-source"]')).not.toBeNull();
    const totals = view.container.querySelector(".chain-dots");
    expect(totals?.getAttribute("aria-label")).toBe("1 queued · 1 finished");
    expect(totals?.querySelectorAll('[data-status="finished"]')).toHaveLength(1);
    expect(totals?.querySelectorAll('[data-status="queued"]')).toHaveLength(1);
  });
});

describe("TaskGraphView narrow stage", () => {
  const linked = [
    makeSnapshot("task-a", { title: "Linked A", status: "running", createdAtMs: 1 }),
    makeSnapshot("task-b", {
      title: "Linked B",
      status: "queued",
      createdAtMs: 2,
      dependencies: [{ taskId: "task-a", condition: "finished" as const }],
    }),
    makeSnapshot("task-c", { title: "Independent C", status: "queued", createdAtMs: 3 }),
  ];

  function renderNarrow(tasks: readonly SnapshotTaskSummary[], width: number, height: number) {
    const widthSpy = vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(width);
    const heightSpy = vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(height);
    try {
      const view = renderGraph(tasks, { current: null }, { selectedTaskId: null });
      fireEvent.resize(window);
      return view;
    } finally {
      widthSpy.mockRestore();
      heightSpy.mockRestore();
    }
  }

  it("lists every Task as a compact scrollable surface on a 390px stage", () => {
    const view = renderNarrow(linked, 390, 720);
    fireEvent.click(view.getByRole("button", { name: "Compact list" }));
    settleCamera();
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage?.classList.contains("atlas-stage-compact")).toBe(true);
    expect(stage?.getAttribute("aria-label")).toBe("Task relationships");
    // No world transform, no unreadable scaled card.
    expect(view.container.querySelector(".atlas-world")).toBeNull();
    const rows = view.container.querySelectorAll(".atlas-compact-row");
    expect(rows).toHaveLength(linked.length);
    expect(Array.from(rows, row => row.querySelector(".task-card-status")?.textContent))
      .toEqual(["Last observed · Running", "Queued", "Queued"]);
    expect(stage?.textContent).toContain("Linked A");
    expect(stage?.textContent).toContain("Independent C");
  });

  it("puts live and waiting work before completed upstream tasks on phones", () => {
    const finished = makeSnapshot("done", { status: "finished" });
    const running = makeSnapshot("running", { status: "running", dependencies: [{ taskId: "done", condition: "finished" }] });
    const waiting = makeSnapshot("waiting", { status: "held", dependencies: [{ taskId: "running", condition: "idle" }] });
    const view = renderNarrow([finished, running, waiting], 390, 844);
    fireEvent.click(view.getByRole("button", { name: "Compact list" }));
    const order = Array.from(view.container.querySelectorAll<HTMLElement>(".atlas-compact-row"), row => row.dataset.taskId);
    expect(order).toEqual(["running", "waiting", "done"]);
  });

  it("keeps cancellation distinct from a failed native run in Compact", () => {
    const task = makeSnapshot("cancel", { status: "cancelled", cancelState: "confirmed" });
    const record = makeTaskRecord(task.id, { ...task, run: {
      endOutcome: "failed", executorKind: "claude", model: null, sessionId: null, startedAtMs: 1, endedAtMs: 2,
    } });
    const tasks = [task];
    const view = render(<TaskCardFactsProvider graph={buildTaskRelationIndex(tasks)} tasks={tasks} workers={[]}
      selected={record} client={new HubClient({ baseUrl: "" })}>
      {renderGraphElement(tasks, { current: null }, { selectedTaskId: null })}
    </TaskCardFactsProvider>);
    fireEvent.click(view.getByRole("button", { name: "Compact list" }));
    settleCamera();
    const row = view.container.querySelector(".atlas-compact-row")!;
    expect(row.getAttribute("data-salience")).toBe("settled");
    expect(row.querySelector(".task-card-status")?.textContent).toBe("Cancelled");
    expect(row.querySelector(".status-icon")?.getAttribute("data-status")).toBe("cancelled");
    expect(row.querySelector(".atlas-compact-signal")?.textContent).toContain("Failed run");
    expect(row.querySelector("button")?.getAttribute("aria-label")).toMatch(/Cancelled.*Cancel confirmed.*Failed run/);
  });

  it("shows one compact signal per task and keeps the handle in the accessible name", () => {
    const task = makeSnapshot("done", { title: "Completed", status: "finished", handle: "dev-12" });
    const view = renderNarrow([task, ...linked], 390, 844);
    fireEvent.click(view.getByRole("button", { name: "Compact list" }));
    settleCamera();
    const row = view.container.querySelector('.atlas-compact-row[data-task-id="done"]');
    const name = row?.querySelector(".atlas-compact-select")?.getAttribute("aria-label");
    expect(name).toContain("@dev-12");
    expect(name).toContain(`Updated ${row?.querySelector(".atlas-compact-signal")?.textContent}`);
    for (const button of view.container.querySelectorAll(".atlas-compact-select")) {
      expect(button.children).toHaveLength(3);
      expect(button.querySelector(".atlas-compact-signal")?.textContent).toBeTruthy();
    }
  });

  it("surfaces a blocked dependency state in compact Held rows", () => {
    const waiting = makeSnapshot("waiting", {
      status: "held",
      title: "Waiting for review",
      dependencies: [
        { taskId: "first", condition: "finished" },
        { taskId: "second", condition: "finished" },
        { taskId: "third", condition: "finished" },
      ],
      blockedBy: [
        { taskId: "first", condition: "finished", status: "running" },
        { taskId: "second", condition: "finished", status: "running" },
        { taskId: "third", condition: "finished", status: "held" },
      ],
    });
    const view = renderNarrow([waiting], 390, 720);
    fireEvent.click(view.getByRole("button", { name: "Compact list" }));
    const row = view.container.querySelector<HTMLElement>('.atlas-compact-row[data-task-id="waiting"]');
    const blockers = row?.querySelector(".atlas-compact-signal")?.textContent ?? "";
    expect(blockers).toContain("Blocked by 3 tasks");
    expect(blockers).toContain("Running");
    expect(blockers).toContain("Held");
  });

  it("keeps keyboard selection on a row and opens its relations in place", () => {
    const view = renderNarrow(linked, 390, 720);
    fireEvent.click(view.getByRole("button", { name: "Compact list" }));
    settleCamera();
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

  it("keeps the full canvas above the narrow breakpoint", () => {
    const view = renderNarrow(linked, 1280, 900);
    settleCamera();
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage");
    expect(stage?.classList.contains("atlas-stage-compact")).toBe(false);
    expect(view.container.querySelector(".atlas-world")).not.toBeNull();
    expect(view.container.querySelectorAll(".atlas-compact-row")).toHaveLength(0);
  });

  it.each([768, 390])("starts with the interactive graph at %ipx and keeps the camera across List", width => {
    const view = renderNarrow(linked, width, 844);
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage")!;
    expect(stage.querySelectorAll(".atlas-node")).toHaveLength(linked.length);
    expect(view.getByRole("button", { name: "Minimap" }).getAttribute("aria-pressed")).toBe("false");
    wheel(stage, { deltaX: 42 });
    const before = transformOf(view.container);
    fireEvent.click(view.getByRole("button", { name: "Compact list" }));
    expect(stage.querySelectorAll(".atlas-compact-row")).toHaveLength(linked.length);
    fireEvent.click(view.getByRole("button", { name: "Return to canvas" }));
    expect(transformOf(view.container)).toBe(before);
  });
});

it("offers readable rows for enlarged text without replacing the canvas", () => {
  const controls: MutableRefObject<TaskGraphControls | null> = { current: null };
  const held = makeSnapshot("held", { status: "held", dependencies: [{ taskId: "task-a", condition: "finished" }],
    blockedBy: [{ taskId: "task-a", condition: "finished", status: "running" }] });
  const view = renderGraph([TASKS[0], held], controls, { selectedTaskId: null });
  const stage = view.container.querySelector<HTMLElement>(".atlas-stage")!;
  const probe = stage.querySelector<HTMLElement>(".atlas-text-probe")!;
  stageSize(stage);
  probe.style.setProperty("--type-body", "13px");
  const resize = (width: number) => {
    Object.defineProperty(probe, "offsetWidth", { configurable: true, value: width });
    fireEvent.resize(window);
  };
  resize(13);
  settleCamera();
  const original = transformOf(view.container);
  resize(26);
  expect(transformOf(view.container)).toBe(original);
  fireEvent.click(view.getByRole("button", { name: "Compact list" }));
  expect(stage.querySelector(".atlas-world")).toBeNull();
  expect(stage.querySelector('[data-status="held"] .atlas-compact-signal')?.textContent).toContain("Running");
  resize(13);
  fireEvent.click(view.getByRole("button", { name: "Return to canvas" }));
  expect(transformOf(view.container)).toBe(original);
});

describe("TaskGraphView standalone columns", () => {
  it("recomputes the grid for a changed Task count and keeps it across a resize", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const many = TASKS.concat(
      Array.from({ length: 10 }, (_value, index) =>
        makeSnapshot(`task-extra-${index}`, { status: "queued", createdAtMs: index + 10 }),
      ),
    );
    const view = renderGraph([TASKS[0]], controlsRef, {
      selectedTaskId: null,
    });
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage") as HTMLElement;
    stageSize(stage);
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    settleCamera();
    expect(new Set(nodeXs(view.container)).size).toBe(1);

    view.rerender(renderGraphElement(many, controlsRef, { selectedTaskId: null }));
    settleCamera();
    expect(new Set(nodeXs(view.container)).size).toBeGreaterThan(1);

    const beforeResize = nodeXs(view.container).join(",");
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    settleCamera();
    // A pure resize within the same scope must not reshuffle the board.
    expect(nodeXs(view.container).join(",")).toBe(beforeResize);
  });

  it("adapts 1:1 screen-space card dimensions across zoom tiers without emitting dead data-lod state", () => {
    const controlsRef: MutableRefObject<TaskGraphControls | null> = { current: null };
    const tasksWithCancelledSteps: SnapshotTaskSummary[] = [
      ...TASKS,
      makeSnapshot("t_cancelled_steps", {
        title: "Cancelled with reported steps",
        status: "cancelled",
        rounds: rounds(6, 6),
      }),
    ];
    const view = renderGraph(tasksWithCancelledSteps, controlsRef, {
      selectedTaskId: null,
    });
    const stage = view.container.querySelector<HTMLElement>(".atlas-stage") as HTMLElement;
    stageSize(stage);
    settleCamera();

    const world = view.container.querySelector<HTMLElement>(".atlas-world") as HTMLElement;
    const node = view.container.querySelector<HTMLElement>(".atlas-node")!;
    const stdWidth = node.style.width;
    const stdHeight = node.style.height;
    expect(stage.hasAttribute("data-lod")).toBe(false);
    expect(world.style.transform).toContain("scale(");

    // Zoom in past 1.25 -> stays standard with fixed card geometry (no Micro resizing)
    act(() => {
      controlsRef.current?.zoomIn();
      controlsRef.current?.zoomIn();
      controlsRef.current?.zoomIn();
    });
    settleCamera();
    expect(stage.hasAttribute("data-lod")).toBe(false);
    expect(node.style.width).toBe(stdWidth);
    expect(node.style.height).toBe(stdHeight);

    // Cancelled tasks must never render a green progress bar
    const cancelledCard = view.container.querySelector<HTMLElement>(
      '[data-task-id="t_cancelled_steps"]',
    )!;
    expect(cancelledCard.querySelector(".atlas-node-progress")).toBeNull();

    // Reset to 1.0 -> standard
    act(() => controlsRef.current?.resetZoom());
    settleCamera();
    expect(stage.hasAttribute("data-lod")).toBe(false);

    // Zoom out keeps fixed card geometry; low-zoom styling remains data-driven.
    act(() => {
      for (let i = 0; i < 6; i += 1) {
        controlsRef.current?.zoomOut();
      }
    });
    settleCamera();
    expect(stage.hasAttribute("data-lod")).toBe(false);
    expect(node.style.width).toBe(stdWidth);
    expect(node.style.height).toBe(stdHeight);
  });
});

it("keeps all large-board tasks on the minimap and locates an offscreen title by keyboard", () => {
  const tasks = Array.from({ length: 200 }, (_, i) => makeSnapshot(`sample-${i}`, { title: `Batch ${i}` }));
  const controls = { current: null } as MutableRefObject<TaskGraphControls | null>;
  const view = renderGraph(tasks, controls, { selectedTaskId: null });
  stageSize(view.container.querySelector<HTMLElement>(".atlas-stage")!);
  fireEvent(window, new Event("resize"));
  settleCamera();
  fireEvent.click(view.getByRole("button", { name: "Minimap" }));
  expect(view.container.querySelectorAll(".atlas-minimap-node")).toHaveLength(tasks.length);
  const input = view.getByLabelText("Locate mapped task");
  fireEvent.change(input, { target: { value: "Batch 199" } });
  fireEvent.keyDown(input, { key: "Enter" });
  expect(useWorkspaceStore.getState().locatedTaskId).toBe("sample-199");
  expect(view.container.querySelector('.atlas-node[data-selected="true"]')?.getAttribute("data-task-id")).toBe("sample-199");
});

it("keeps non-matches on the map as context but excludes them from keyboard location", () => {
  const tasks = Array.from({ length: 120 }, (_, i) => makeSnapshot(`sample-${i}`, { title: `Batch ${i}` }));
  const view = render(<TaskGraphView tasks={tasks.slice(0, 1)} allTasks={tasks} filterActive workers={[]}
    activeStatusLabel="Running" scopeKey="all" onClearFilter={NOOP} onSelectTask={NOOP}
    onClearSelection={NOOP} controlsRef={{ current: null }} />);
  stageSize(view.container.querySelector<HTMLElement>(".atlas-stage")!);
  fireEvent(window, new Event("resize"));
  settleCamera();
  fireEvent.click(view.getByRole("button", { name: "Minimap" }));
  expect(view.container.querySelectorAll(".atlas-minimap-node[data-filtered]")).toHaveLength(119);
  const input = view.getByLabelText("Locate mapped task");
  fireEvent.change(input, { target: { value: "Batch 119" } });
  fireEvent.keyDown(input, { key: "Enter" });
  expect(view.getByText("No matches")).toBeTruthy();
  expect(useWorkspaceStore.getState().locatedTaskId).toBeNull();
});
