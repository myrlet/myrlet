/**
 * Work Atlas Board behaviour: card click, canvas pan, card drag with persisted
 * offsets, Arrange / Restore, framing controls, and unobtainable storage.
 *
 * These tests mount `TaskGraphView` directly so the Board's own state —
 * transform, offsets, focus — is asserted without the rest of the workspace.
 */

import "@testing-library/jest-dom/vitest";

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { TaskGraphView } from "../../components/TaskGraphView";
import type { AtlasBoardMeta, TaskGraphControls } from "../../components/TaskGraphView";
import { DEFAULT_ATLAS_STORAGE_KEY } from "../../components/atlas/atlasOffsets";
import { COL_GAP, NODE_HEIGHT, NODE_WIDTH } from "../../components/workAtlasLayout";

/* --------------------------------------------------------------------- */
/* Fixtures                                                               */
/* --------------------------------------------------------------------- */

const CREATED_MS = 1_700_000_000_000;

function task(overrides: Partial<SnapshotTaskSummary> & Pick<SnapshotTaskSummary, "id" | "title">): SnapshotTaskSummary {
  const { id, title, ...rest } = overrides;
  return {
    id,
    title,
    parentTaskId: null,
    rootTaskId: id,
    depth: 1,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    workspaceId: "general",
    status: "held",
    ownerWorkerId: null,
    createdAtMs: CREATED_MS,
    updatedAtMs: CREATED_MS,
    finishedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    cancelState: null,
    progressSummary: null,
    activityCount: 0,
    subtree: { total: 1, held: 1, queued: 0, dispatched: 0, finished: 0, cancelled: 0 },
    ...rest,
  };
}

const ROOT = task({ id: "root", title: "Root task" });
const CHILD = task({
  id: "child",
  title: "Child task",
  parentTaskId: "root",
  rootTaskId: "root",
  depth: 2,
  subtree: { total: 1, held: 1, queued: 0, dispatched: 0, finished: 0, cancelled: 0 },
});
/** An unrelated standalone root, so selection has something to dim. */
const OTHER = task({ id: "other", title: "Other task", createdAtMs: CREATED_MS + 1 });
const TASKS = [ROOT, CHILD] as const;
const WORKERS: readonly WorkerRecord[] = [];

/** The deterministic layout for ROOT → CHILD: the child starts one column right. */
const ROOT_BASE = { x: 0, y: 0 };
const CHILD_BASE = { x: NODE_WIDTH + COL_GAP, y: 0 };
/* Wide enough that a two-card board fits at natural size (scale 1): Fit never
   magnifies past 100%, so a narrower stage frames it slightly smaller. */
const VIEWPORT_WIDTH = 900;
const VIEWPORT_HEIGHT = 600;
/** Stubbed stage size. A test shrinks it to mimic the docked Workers rail. */
let stageSize = { width: VIEWPORT_WIDTH, height: VIEWPORT_HEIGHT };

interface Mounted {
  readonly controls: { current: TaskGraphControls | null };
  readonly meta: AtlasBoardMeta[];
  readonly selected: string[];
  readonly cleared: number;
}

function mountBoard(options: {
  tasks?: readonly SnapshotTaskSummary[];
  /** Every Task in scope; defaults to `tasks` (dim and hide coincide unfiltered). */
  allTasks?: readonly SnapshotTaskSummary[];
  filterMode?: "dim" | "hide";
  filterActive?: boolean;
  selectedTaskId?: string | null;
  storageKey?: string;
  onSelectTask?: (taskId: string) => void;
  onClearSelection?: () => void;
} = {}): Mounted {
  const controls: { current: TaskGraphControls | null } = { current: null };
  const meta: AtlasBoardMeta[] = [];
  const selected: string[] = [];
  let cleared = 0;
  const tasks = options.tasks ?? TASKS;
  render(
    <TaskGraphView
      tasks={tasks}
      allTasks={options.allTasks ?? tasks}
      filterMode={options.filterMode ?? "hide"}
      filterActive={options.filterActive ?? false}
      workers={WORKERS}
      selectedTaskId={options.selectedTaskId ?? null}
      inspectorOpen={false}
      activeStatusLabel={null}
      scopeKey="test-scope"
      onToggleInspector={() => undefined}
      onClearFilter={() => undefined}
      onFit={() => controls.current?.fit()}
      onArrange={() => controls.current?.arrange()}
      onRestore={() => controls.current?.restore()}
      onSelectTask={(taskId) => {
        selected.push(taskId);
        options.onSelectTask?.(taskId);
      }}
      onClearSelection={() => {
        cleared += 1;
        options.onClearSelection?.();
      }}
      onBoardMetaChange={(next) => meta.push(next)}
      controlsRef={controls}
      storageKey={options.storageKey ?? DEFAULT_ATLAS_STORAGE_KEY}
    />,
  );
  return {
    controls,
    meta,
    selected,
    get cleared() {
      return cleared;
    },
  };
}

const stage = (): HTMLElement => screen.getByLabelText("Task graph canvas");
const card = (id: string): HTMLElement =>
  document.querySelector(`.atlas-node[data-task-id="${id}"]`) as HTMLElement;
const world = (): HTMLElement => document.querySelector(".atlas-world") as HTMLElement;
/** Shrink the stage the way the docked Workers rail does, then let it settle. */
const resizeStage = (width: number): void => {
  stageSize = { width, height: stageSize.height };
  act(() => {
    window.dispatchEvent(new Event("resize"));
  });
};
const dockButton = (name: RegExp): HTMLElement =>
  screen.getByRole("button", { name });

/** A jsdom `PointerEvent`; jsdom ships none, and React reads `clientX` off it. */
class TestPointerEvent extends MouseEvent {
  readonly pointerId: number;
  readonly pointerType = "mouse";
  readonly isPrimary = true;
  constructor(type: string, init: PointerEventInit = {}) {
    super(type, { bubbles: true, cancelable: true, ...init });
    this.pointerId = init.pointerId ?? 1;
  }
}

const pointer = (type: string, clientX: number, clientY: number, button = 0): MouseEvent =>
  new TestPointerEvent(type, { clientX, clientY, button });

/** Dispatch a real pointer event instance, so `clientX` reaches the handler. */
const press = (target: Element, event: MouseEvent): void => {
  fireEvent(target, event);
};

function storedOffsets(storageKey = DEFAULT_ATLAS_STORAGE_KEY): unknown {
  const raw = window.localStorage.getItem(storageKey);
  return raw === null ? null : JSON.parse(raw);
}

beforeEach(() => {
  window.localStorage.clear();
  stageSize = { width: VIEWPORT_WIDTH, height: VIEWPORT_HEIGHT };
  vi.stubGlobal("PointerEvent", TestPointerEvent);
  /* jsdom has no layout and no pointer capture; both are stubbed so the Board's
     own logic — not the environment — is what these tests exercise. */
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    get: () => stageSize.width,
  });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", {
    configurable: true,
    get: () => stageSize.height,
  });
  /* jsdom ships no ResizeObserver, so the hook's window-resize fallback is the
     path a stage resize takes here. */
  vi.stubGlobal("ResizeObserver", undefined);
  Object.assign(HTMLElement.prototype, {
    setPointerCapture: function setPointerCapture(): void {
      /* No-op: gesture state lives in the hook, not the DOM. */
    },
    releasePointerCapture: function releasePointerCapture(): void {
      /* No-op. */
    },
    hasPointerCapture: function hasPointerCapture(): boolean {
      return true;
    },
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  window.localStorage.clear();
  delete (HTMLElement.prototype as unknown as { clientWidth?: number }).clientWidth;
  delete (HTMLElement.prototype as unknown as { clientHeight?: number }).clientHeight;
  delete (HTMLElement.prototype as unknown as { setPointerCapture?: unknown }).setPointerCapture;
  delete (HTMLElement.prototype as unknown as { releasePointerCapture?: unknown }).releasePointerCapture;
  delete (HTMLElement.prototype as unknown as { hasPointerCapture?: unknown }).hasPointerCapture;
});

/* --------------------------------------------------------------------- */
/* Rendering and selection                                                */
/* --------------------------------------------------------------------- */

describe("Board canvas rendering", () => {
  it("renders one card per Task plus the real Parent edge and no Group chrome", () => {
    mountBoard();

    expect(document.querySelectorAll(".atlas-node")).toHaveLength(2);
    expect(card("root")).toHaveAttribute("style", expect.stringContaining(`left: ${ROOT_BASE.x}px`));
    expect(card("child").style.left).toBe(`${CHILD_BASE.x}px`);
    expect(card("child").style.top).toBe(`${CHILD_BASE.y}px`);
    expect(card("root").style.width).toBe(`${NODE_WIDTH}px`);
    expect(card("root").style.height).toBe(`${NODE_HEIGHT}px`);

    const edges = document.querySelectorAll(".atlas-edge");
    expect(edges).toHaveLength(1);
    expect(edges[0]).toHaveAttribute("data-kind", "parent");

    expect(document.querySelector(".atlas-group-header")).toBeNull();
    expect(document.body).not.toHaveTextContent("TASK GROUP");
  });

  it("selects a card by click and by keyboard, and clears the selection on an empty canvas click", () => {
    const board = mountBoard({ selectedTaskId: null });

    fireEvent.click(card("child"));
    expect(board.selected).toEqual(["child"]);

    fireEvent.keyDown(card("root"), { key: "Enter" });
    fireEvent.keyDown(card("root"), { key: " " });
    expect(board.selected).toEqual(["child", "root", "root"]);

    press(stage(), pointer("pointerdown", 500, 500));
    press(stage(), pointer("pointerup", 500, 500));
    expect(board.cleared).toBe(1);
  });

  it("dims unrelated cards around the selection but keeps their titles", () => {
    mountBoard({ tasks: [ROOT, CHILD, OTHER], selectedTaskId: "child" });
    // The ancestor stays part of the highlighted relationship path.
    expect(card("root")).not.toHaveAttribute("data-dimmed");
    expect(card("child")).not.toHaveAttribute("data-dimmed");
    expect(card("other")).toHaveAttribute("data-dimmed", "true");
    expect(card("other").querySelector(".atlas-node-title")?.textContent).toBe("Other task");
  });

  it("shows the empty board states and clears an active filter", () => {
    const clearFilter = vi.fn();
    const controls: { current: TaskGraphControls | null } = { current: null };
    render(
      <TaskGraphView
        tasks={[]}
        allTasks={[]}
        filterMode="hide"
        filterActive
        workers={[]}
        selectedTaskId={null}
        inspectorOpen={false}
        activeStatusLabel="Queued"
        scopeKey="test-scope"
        onToggleInspector={() => undefined}
        onClearFilter={clearFilter}
        onFit={() => undefined}
        onArrange={() => undefined}
        onRestore={() => undefined}
        onSelectTask={() => undefined}
        onClearSelection={() => undefined}
        onBoardMetaChange={() => undefined}
        controlsRef={controls}
      />,
    );

    expect(
      screen.getByText("No Tasks match the current filter in this workspace"),
    ).toBeInTheDocument();
    expect(document.querySelectorAll(".atlas-node")).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: /clear filter/i }));
    expect(clearFilter).toHaveBeenCalledTimes(1);
  });
});

/* --------------------------------------------------------------------- */
/* Dim | Hide filter mode                                                 */
/* --------------------------------------------------------------------- */

describe("Board filter mode", () => {
  /** Only ROOT matches the status filter; CHILD and OTHER do not. */
  const MATCHING = [ROOT] as const;
  const ALL = [ROOT, CHILD, OTHER] as const;

  it("keeps every card in place and mutes the non-matching ones in dim mode", () => {
    mountBoard({ allTasks: ALL, tasks: MATCHING, filterMode: "dim", filterActive: true });

    // Every card still renders, at its own layout position.
    expect(document.querySelectorAll(".atlas-node")).toHaveLength(3);
    expect(card("root")).not.toHaveAttribute("data-filtered");
    expect(card("child")).toHaveAttribute("data-filtered", "out");
    expect(card("other")).toHaveAttribute("data-filtered", "out");
    // A filtered-out card stays readable but leaves the pointer/tab reach.
    expect(card("child").querySelector(".atlas-node-title")?.textContent).toBe("Child task");
    expect(card("child")).toHaveAttribute("tabindex", "-1");
  });

  it("renders only matching cards and re-frames in hide mode", () => {
    mountBoard({ allTasks: ALL, tasks: MATCHING, filterMode: "hide", filterActive: true });

    expect(document.querySelectorAll(".atlas-node")).toHaveLength(1);
    expect(card("root")).not.toBeNull();
    expect(card("child")).toBeNull();
    expect(card("other")).toBeNull();
    // Hide re-frames the visible set; dim never changes the layout.
    expect(world().style.transform).toContain("scale(1)");
  });

  it("keeps dim layout identical to the unfiltered board while muting non-matches", () => {
    mountBoard({ allTasks: ALL, tasks: ALL, filterMode: "dim", filterActive: false });
    const unfiltered = world().style.transform;
    const positions = ["root", "child", "other"].map((id) => card(id).style.left);
    cleanup();

    mountBoard({ allTasks: ALL, tasks: MATCHING, filterMode: "dim", filterActive: true });
    // Positions are untouched by dim mode; only the filter attribute changes.
    expect(["root", "child", "other"].map((id) => card(id).style.left)).toEqual(positions);
    expect(card("child")).toHaveAttribute("data-filtered", "out");
    // The frame is the same layout frame, not a new hide-mode crop.
    expect(world().style.transform).toBe(unfiltered);
  });

  it("never marks a card filtered-out while no filter is active", () => {
    mountBoard({ allTasks: ALL, tasks: ALL, filterMode: "dim", filterActive: false });
    expect(document.querySelectorAll('.atlas-node[data-filtered="out"]')).toHaveLength(0);
  });
});

/* --------------------------------------------------------------------- */
/* Pan, drag, and persisted offsets                                      */
/* --------------------------------------------------------------------- */

describe("Board gestures and stored offsets", () => {
  it("pans the canvas by dragging empty space and ignores sub-threshold presses", () => {
    mountBoard();
    const before = world().style.transform;

    press(stage(), pointer("pointerdown", 500, 500));
    press(stage(), pointer("pointermove", 503, 502));
    expect(world().style.transform).toBe(before);

    press(stage(), pointer("pointermove", 530, 520));
    expect(world().style.transform).not.toBe(before);
    expect(world().style.transform).toContain("scale(1)");
    press(stage(), pointer("pointerup", 530, 520));
  });

  it("drags a card, doubles the gesture in world space, and persists the snapped offset once", () => {
    mountBoard();
    const before = world().style.transform;

    press(card("root"), pointer("pointerdown", 100, 100));
    press(card("root"), pointer("pointermove", 160, 140));

    // The card follows the pointer while the camera stays put.
    expect(world().style.transform).toBe(before);
    expect(card("root").style.left).toBe(`${ROOT_BASE.x + 60}px`);
    expect(card("root").style.top).toBe(`${ROOT_BASE.y + 40}px`);
    expect(card("root")).toHaveAttribute("data-dragging", "true");
    // Nothing is written mid-drag.
    expect(storedOffsets()).toBeNull();

    press(card("root"), pointer("pointerup", 160, 140));
    expect(card("root")).toHaveAttribute("data-dragging", "false");
    // Settled to the 12px grid measured from the layout position: (60, 40) → (60, 36).
    expect(storedOffsets()).toEqual({ root: { x: 60, y: 36 } });
    expect(card("root").style.left).toBe("60px");
    expect(card("root").style.top).toBe("36px");
  });

  it("scales a drag by the current zoom so the card tracks the pointer", () => {
    /* Zoom lives in the status bar now; these isolated mounts drive it through
       the Board's own controls instead. */
    const board = mountBoard();
    act(() => board.controls.current?.zoomIn());
    const scale = Number(/scale\(([\d.]+)\)/.exec(world().style.transform)?.[1]);
    expect(scale).toBeGreaterThan(1);

    press(card("root"), pointer("pointerdown", 100, 100));
    press(card("root"), pointer("pointermove", 150, 100));
    press(card("root"), pointer("pointerup", 150, 100));

    const offset = 50 / scale;
    expect(card("root").style.left).toBe(`${Math.round(offset / 12) * 12}px`);
  });

  it("treats a card press below the threshold as a click, not a drag", () => {
    const board = mountBoard();
    press(card("child"), pointer("pointerdown", 200, 200));
    press(card("child"), pointer("pointermove", 202, 201));
    press(card("child"), pointer("pointerup", 202, 201));
    expect(storedOffsets()).toBeNull();
    expect(card("child").style.left).toBe(`${CHILD_BASE.x}px`);
    expect(board.cleared).toBe(0);
  });

  it("applies offsets already stored for this board on mount", () => {
    window.localStorage.setItem(
      DEFAULT_ATLAS_STORAGE_KEY,
      JSON.stringify({ root: { x: 24, y: 36 }, child: { x: -12, y: 0 } }),
    );
    mountBoard();

    expect(card("root").style.left).toBe(`${ROOT_BASE.x + 24}px`);
    expect(card("root").style.top).toBe(`${ROOT_BASE.y + 36}px`);
    expect(card("child").style.left).toBe(`${CHILD_BASE.x - 12}px`);
    expect(card("child").style.top).toBe(`${CHILD_BASE.y}px`);
  });

  it("starts clean when offsets are unavailable and keeps dragging non-fatal", () => {
    vi.spyOn(Storage.prototype, "getItem").mockReturnValue(
      JSON.stringify({ root: { x: "nope", y: 4 } }),
    );
    mountBoard();
    expect(card("root").style.left).toBe(`${ROOT_BASE.x}px`);

    vi.restoreAllMocks();
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("QuotaExceededError");
    });
    press(card("root"), pointer("pointerdown", 100, 100));
    press(card("root"), pointer("pointermove", 160, 140));
    press(card("root"), pointer("pointerup", 160, 140));
    // The Board keeps the moved card for this session; only persistence failed.
    expect(card("root").style.left).toBe("60px");
  });

  it("reads a second board's offsets when its storage key changes", () => {
    const otherKey = "myrlet.atlas.positions.other";
    window.localStorage.setItem(otherKey, JSON.stringify({ root: { x: 48, y: 0 } }));
    const controls: { current: TaskGraphControls | null } = { current: null };
    const view = (storageKey: string) => (
      <TaskGraphView
        tasks={TASKS}
        allTasks={TASKS}
        filterMode="hide"
        filterActive={false}
        workers={[]}
        selectedTaskId={null}
        inspectorOpen={false}
        activeStatusLabel={null}
      scopeKey="test-scope"
        onToggleInspector={() => undefined}
        onClearFilter={() => undefined}
        onFit={() => undefined}
        onArrange={() => undefined}
        onRestore={() => undefined}
        onSelectTask={() => undefined}
        onClearSelection={() => undefined}
        onBoardMetaChange={() => undefined}
        controlsRef={controls}
        storageKey={storageKey}
      />
    );
    const { rerender } = render(view(DEFAULT_ATLAS_STORAGE_KEY));
    expect(card("root").style.left).toBe("0px");

    rerender(view(otherKey));
    expect(card("root").style.left).toBe("48px");
  });
});

/* --------------------------------------------------------------------- */
/* Arrange and Restore                                                   */
/* --------------------------------------------------------------------- */

describe("Board Arrange and Restore", () => {
  it("arranges stored offsets back to the layout and restores them from the snapshot", () => {
    window.localStorage.setItem(
      DEFAULT_ATLAS_STORAGE_KEY,
      JSON.stringify({ root: { x: 24, y: 24 } }),
    );
    mountBoard();
    expect(card("root").style.left).toBe("24px");
    expect(screen.queryByRole("button", { name: /restore/i })).toBeNull();

    fireEvent.click(dockButton(/^Arrange$/));
    expect(card("root").style.left).toBe(`${ROOT_BASE.x}px`);
    expect(card("root").style.top).toBe(`${ROOT_BASE.y}px`);
    expect(window.localStorage.getItem(DEFAULT_ATLAS_STORAGE_KEY)).toBeNull();
    expect(screen.getByRole("button", { name: /restore/i })).toBeInTheDocument();

    fireEvent.click(dockButton(/^Restore$/));
    expect(card("root").style.left).toBe("24px");
    expect(storedOffsets()).toEqual({ root: { x: 24, y: 24 } });
    expect(screen.queryByRole("button", { name: /restore/i })).toBeNull();
  });

  it("offers nothing to restore when the layout was already arranged", () => {
    mountBoard();
    fireEvent.click(dockButton(/^Arrange$/));
    expect(screen.queryByRole("button", { name: /restore/i })).toBeNull();
  });

  it("publishes zoom and restore state to the status bar", () => {
    window.localStorage.setItem(
      DEFAULT_ATLAS_STORAGE_KEY,
      JSON.stringify({ root: { x: 12, y: 0 } }),
    );
    const board = mountBoard();

    const latest = board.meta[board.meta.length - 1];
    expect(latest).toEqual({ zoomPercent: 100, canRestore: false });

    fireEvent.click(dockButton(/^Arrange$/));
    const arranged = board.meta[board.meta.length - 1];
    expect(arranged?.canRestore).toBe(true);
    expect(arranged?.zoomPercent).toBe(100);
  });
});

/* --------------------------------------------------------------------- */
/* Controls contract, framing, zoom, minimap                             */
/* --------------------------------------------------------------------- */

describe("Board framing controls", () => {
  it("exposes fit, focus, reset, arrange, and restore through controlsRef", () => {
    const board = mountBoard({ selectedTaskId: "child" });
    const controls = board.controls.current;
    expect(controls).not.toBeNull();
    for (const name of [
      "fit",
      "focusSelected",
      "resetZoom",
      "zoomIn",
      "zoomOut",
      "arrange",
      "restore",
    ] as const) {
      expect(typeof controls?.[name]).toBe("function");
    }

    const fitted = world().style.transform;
    act(() => board.controls.current?.zoomIn());
    expect(world().style.transform).not.toBe(fitted);

    act(() => board.controls.current?.fit());
    expect(world().style.transform).toBe(fitted);

    act(() => board.controls.current?.zoomIn());
    act(() => board.controls.current?.resetZoom());
    expect(world().style.transform).toContain("scale(1)");

    act(() => board.controls.current?.arrange());
    expect(world().style.transform).toContain("scale(1)");
  });

  it("focuses the selected card at the viewport center and no-ops without a selection", () => {
    const unselected = mountBoard();
    const before = world().style.transform;
    act(() => unselected.controls.current?.focusSelected());
    expect(world().style.transform).toBe(before);
    cleanup();

    mountBoard({ selectedTaskId: "child" });
    act(() => screen.getByRole("button", { name: /focus/i }).click());
    // CHILD_BASE center at scale 1 maps to the exact viewport center.
    const transform = world().style.transform;
    const panX = Number(/translate\(([-\d.]+)px/.exec(transform)?.[1]);
    expect(panX).toBeCloseTo(VIEWPORT_WIDTH / 2 - (CHILD_BASE.x + NODE_WIDTH / 2), 5);
  });

  it("shows Focus only with a selection and toggles the Inspector pressed state", () => {
    mountBoard({ selectedTaskId: null });
    expect(screen.queryByRole("button", { name: /focus/i })).toBeNull();
    expect(dockButton(/^Inspector$/)).toHaveAttribute("aria-pressed", "false");
    cleanup();

    mountBoard({ selectedTaskId: "root" });
    expect(screen.getByRole("button", { name: /focus/i })).toBeInTheDocument();
  });

  it("zooms toward a readable first frame and frames the atlas on Fit", () => {
    const board = mountBoard();
    // A wide stage lands on the whole atlas at natural size.
    expect(world().style.transform).toContain("scale(1)");

    act(() => board.controls.current?.zoomOut());
    expect(Number(/scale\(([\d.]+)\)/.exec(world().style.transform)?.[1])).toBeLessThan(1);
    act(() => board.controls.current?.zoomIn());
    act(() => board.controls.current?.resetZoom());
    expect(world().style.transform).toContain("scale(1)");
  });

  it("starts the minimap collapsed on a phone and open on desktop", () => {
    const media = (matches: boolean): void => {
      vi.stubGlobal(
        "matchMedia",
        vi.fn((query: string) => ({
          matches: query.includes("max-width: 720px") ? matches : false,
          media: query,
          onchange: null,
          addEventListener: () => undefined,
          removeEventListener: () => undefined,
          addListener: () => undefined,
          removeListener: () => undefined,
          dispatchEvent: () => true,
        })),
      );
    };

    media(false);
    mountBoard();
    expect(document.querySelector(".atlas-minimap")).toHaveAttribute("data-collapsed", "false");
    expect(screen.getByRole("button", { name: /collapse minimap/i })).toBeInTheDocument();
    cleanup();

    media(true);
    mountBoard();
    expect(document.querySelector(".atlas-minimap")).toHaveAttribute("data-collapsed", "true");
    expect(screen.getByRole("button", { name: /expand minimap/i })).toBeInTheDocument();
  });

  it("pans the canvas to the world point clicked in the minimap body", () => {
    mountBoard();
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(
      new DOMRect(0, 0, 176, 112),
    );
    const transformBefore = world().style.transform;
    fireEvent.click(
      screen.getByRole("button", { name: /minimap overview/i }),
      { clientX: 88, clientY: 56 },
    );
    expect(world().style.transform).not.toBe(transformBefore);
  });
});

describe("Stage resize", () => {
  it("re-frames a narrowed stage exactly like a fresh load at that size", () => {
    mountBoard();
    const wide = world().style.transform;

    /* The Workers rail docks at 1025px and takes up to 536px, so the stage can
       end up far narrower than the frame it was given. */
    resizeStage(420);
    const narrowed = world().style.transform;
    expect(narrowed).not.toBe(wide);

    cleanup();
    stageSize = { width: 420, height: VIEWPORT_HEIGHT };
    mountBoard();
    expect(world().style.transform).toBe(narrowed);
  });

  it("keeps a camera the user panned through a stage resize", () => {
    mountBoard();
    press(stage(), pointer("pointerdown", 400, 400));
    press(stage(), pointer("pointermove", 500, 460));
    press(stage(), pointer("pointerup", 500, 460));
    const panned = world().style.transform;

    resizeStage(420);
    expect(world().style.transform).toBe(panned);
  });

  it("leaves the camera alone when only the layout changes", () => {
    mountBoard();
    const framed = world().style.transform;

    press(card("child"), pointer("pointerdown", 400, 200));
    press(card("child"), pointer("pointermove", 460, 200));
    press(card("child"), pointer("pointerup", 460, 200));
    expect(world().style.transform).toBe(framed);
  });
});
