import { act, fireEvent, render } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

import type { SnapshotTaskSummary } from "../api/types";
import { setupAtlas, settleCamera, stageSize, wheel } from "../test/atlas";
import { makeSnapshot } from "../test/fixtures";
import { TaskGraphView, type TaskGraphControls } from "./TaskGraphView";
import { MAX_SCALE, MIN_SCALE } from "./atlas/atlasViewport";

beforeEach(setupAtlas);

function board(tasks: SnapshotTaskSummary[] = [makeSnapshot("only")], height = 800) {
  const controls: { current: TaskGraphControls | null } = { current: null };
  const graph = (items: SnapshotTaskSummary[]) => (
    <TaskGraphView tasks={items} allTasks={items} workers={[]} filterActive={false}
      activeStatusLabel={null} scopeKey="gestures" onClearFilter={vi.fn()} onSelectTask={vi.fn()}
      onClearSelection={vi.fn()} controlsRef={controls} />
  );
  const ui = render(graph(tasks));
  const stage = ui.container.querySelector<HTMLElement>(".atlas-stage")!;
  stageSize(stage);
  Object.defineProperty(stage, "clientHeight", { configurable: true, value: height });
  fireEvent(window, new Event("resize"));
  const fit = () => {
    act(() => controls.current!.fit());
    settleCamera();
  };
  fit();
  return { ...ui, stage, fit, camera: () => controls.current!.getCamera(),
    replace: (items: SnapshotTaskSummary[]) => ui.rerender(graph(items)) };
}

it("scales by wheel distance, ignores horizontal pinch noise and preserves the local anchor", () => {
  const { stage, camera } = board();
  vi.spyOn(stage, "getBoundingClientRect").mockReturnValue(new DOMRect(91.5, 62.75, 1200, 800));
  const start = camera();
  const pinch = (deltaY: number) => wheel(stage, { clientX: 621, clientY: 358, ctrlKey: true, deltaX: 1, deltaY });
  pinch(0);
  expect(camera()).toEqual(start);
  pinch(-0.25);
  expect(camera().scale).toBeGreaterThan(1);
  expect(camera().scale).toBeLessThan(1.01);
  for (let i = 0; i < 19; i++) pinch(-5.25);
  const zoomed = camera();
  expect(zoomed.scale).toBeCloseTo(1.12, 10);
  expect(zoomed.panX + (529.5 - start.panX) * zoomed.scale).toBeCloseTo(529.5, 9);
  expect(zoomed.panY + (295.25 - start.panY) * zoomed.scale).toBeCloseTo(295.25, 9);
  wheel(stage, { clientX: 621, clientY: 358, metaKey: true, deltaY: 100 });
  for (const key of ["scale", "panX", "panY"] as const) expect(camera()[key]).toBeCloseTo(start[key], 9);
});

it("normalizes line and page pans and clamps zoom controls at the actual, not rounded, scale", () => {
  const { stage, camera, getByRole } = board();
  const start = camera();
  wheel(stage, { deltaMode: 1, deltaX: 2, deltaY: -3 });
  expect(camera()).toEqual({ ...start, panX: start.panX - 32, panY: start.panY + 48 });
  wheel(stage, { deltaMode: 2, shiftKey: true, deltaY: 0.25 });
  expect(camera().panX).toBe(start.panX - 32 - 300);
  const pinch = (deltaY: number) => wheel(stage, { clientX: 600, clientY: 400, ctrlKey: true, deltaY });
  pinch(-440);
  expect(camera().scale).toBeLessThan(MAX_SCALE);
  expect(Math.round(camera().scale * 100)).toBe(165);
  const zoomIn = getByRole("button", { name: "Zoom in" });
  expect(zoomIn.getAttribute("aria-disabled")).toBeNull();
  fireEvent.click(zoomIn);
  expect(camera().scale).toBe(MAX_SCALE);
  expect(zoomIn.getAttribute("aria-disabled")).toBe("true");
  pinch(5000);
  expect(camera().scale).toBe(MIN_SCALE);
  expect(getByRole("button", { name: "Zoom out" }).getAttribute("aria-disabled")).toBe("true");
});

it("keeps Fit inert on an empty stage and re-frames a new single card after the board empties", () => {
  const { stage, camera, fit, replace } = board([]);
  const empty = camera();
  wheel(stage, { deltaY: -100, ctrlKey: true });
  fit();
  expect(camera()).toEqual(empty);
  expect(stage.querySelector(".atlas-world")).toBeNull();
  replace([makeSnapshot("first")]);
  const initial = camera();
  fit();
  const { panX, panY, scale } = camera();
  expect(scale).toBe(1);
  const zone = stage.querySelector<HTMLElement>(".atlas-standalone-zone")!;
  expect(panX + parseFloat(zone.style.left) + parseFloat(zone.style.width) / 2).toBeCloseTo(600);
  expect(panY + parseFloat(zone.style.top) + parseFloat(zone.style.height) / 2).toBeCloseTo(401);
  wheel(stage, { deltaY: 150 });
  replace([]);
  replace([makeSnapshot("next")]);
  expect(camera()).toEqual(initial);
});

it("fits all 240 standalone cards above the docks, even below 5%, without reversing zoom-out", () => {
  const { stage, camera } = board(Array.from({ length: 240 }, (_, i) => makeSnapshot(`card-${i}`)), 420);
  const view = camera();
  expect(view.scale).toBeGreaterThan(0);
  expect(view.scale).toBeLessThan(0.05);
  const zone = stage.querySelector<HTMLElement>(".atlas-standalone-zone")!;
  const top = view.panY + parseFloat(zone.style.top) * view.scale;
  expect(top).toBeCloseTo(76);
  expect(top + parseFloat(zone.style.height) * view.scale).toBeCloseTo(420 - 74);
  expect(stage.querySelectorAll(".atlas-node")).toHaveLength(240);
  wheel(stage, { ctrlKey: true, deltaY: 100 });
  expect(camera()).toEqual(view);
  Object.defineProperty(stage, "clientHeight", { configurable: true, value: 330 });
  fireEvent(window, new Event("resize"));
  expect(camera().scale).toBeCloseTo((330 - 76 - 74) / parseFloat(zone.style.height), 10);
});

// jsdom does not implement pointer capture. Dispatch the same pointer samples
// the captured element receives, including a final position only on release.
function pointer(target: HTMLElement, type: string, clientX: number, clientY: number) {
  const event = new MouseEvent(type, { clientX, clientY, bubbles: true, buttons: type === "pointerup" ? 0 : 1 });
  fireEvent(target, Object.assign(event, { pointerId: 1, isPrimary: true }));
}

it("only applies the remaining drag distance after zooming while the pointer is held", () => {
  const { stage, camera } = board();
  stage.setPointerCapture = vi.fn();
  stage.hasPointerCapture = () => false;
  pointer(stage, "pointerdown", 200, 120);
  pointer(stage, "pointermove", 230, 125);
  wheel(stage, { ctrlKey: true, clientX: 230, clientY: 125, deltaY: -100 });
  const zoomed = camera();
  pointer(stage, "pointerup", 232, 125);
  expect(camera()).toEqual({ ...zoomed, panX: zoomed.panX + 2 });
});

it("tracks off-center map grabs and canvas release without a second jump on click", () => {
  const { stage, camera, getByRole, container } = board(Array.from({ length: 24 }, (_, i) => makeSnapshot(`node-${i}`)));
  fireEvent.click(container.querySelector(".atlas-scale")!);
  settleCamera();
  const trigger = getByRole("button", { name: "Minimap" });
  expect(trigger.getAttribute("aria-pressed")).toBe("false");
  fireEvent.click(trigger);
  const map = getByRole("button", { name: "Dependency graph map" });
  map.setPointerCapture = stage.setPointerCapture = vi.fn();
  stage.hasPointerCapture = () => false;
  fireEvent.keyDown(map, { key: "Enter" });
  fireEvent.click(map, { detail: 0 });
  const rect = container.querySelector<HTMLElement>(".atlas-minimap-viewport")!.style;
  const y = Math.ceil(parseFloat(rect.top)) + 2;
  const x = Math.ceil(parseFloat(rect.left)) + 2;
  const before = camera();
  const mapScale = parseFloat(rect.height) / 800;
  pointer(map, "pointerdown", x, y);
  for (const dy of [3, 9, 4, 11, 5]) {
    pointer(map, "pointermove", x, y + dy);
    expect(camera().panY).toBeCloseTo(before.panY - dy / mapScale);
  }
  pointer(map, "pointerup", x, y + 8);
  fireEvent.click(map, { detail: 1, clientX: x, clientY: y + 8 });
  expect(camera().panY).toBeCloseTo(before.panY - 8 / mapScale);
  const moved = camera();
  pointer(stage, "pointerdown", 400, 300);
  pointer(stage, "pointermove", 422, 305);
  pointer(stage, "pointerup", 431, 312);
  expect(camera()).toEqual({ ...moved, panX: moved.panX + 31, panY: moved.panY + 12 });
  expect(parseFloat(rect.top)).toBeCloseTo((112 - parseFloat(rect.height)) / 2 + 8 - 12 * mapScale);
});

it("does not snap a clipped viewport back to the board on the first map drag sample", () => {
  const { stage, camera, getByRole, container } = board();
  wheel(stage, { deltaX: 510 });
  const start = camera();
  fireEvent.click(getByRole("button", { name: "Minimap" }));
  const map = getByRole("button", { name: "Dependency graph map" });
  map.setPointerCapture = vi.fn();
  const rect = container.querySelector<HTMLElement>(".atlas-minimap-viewport")!.style;
  const marker = container.querySelector<HTMLElement>(".atlas-minimap-node")!.style;
  const scale = parseFloat(marker.width) / 320;
  const x = Math.ceil(parseFloat(rect.left)) + 3;
  pointer(map, "pointerdown", x, 56);
  pointer(map, "pointermove", x + 4, 56);
  expect(camera().panX).toBeCloseTo(start.panX - 4 / scale);
  expect(camera().panY).toBeCloseTo(start.panY);
  pointer(map, "pointercancel", x + 4, 56);
  pointer(map, "pointermove", x + 8, 56);
  expect(camera().panX).toBeCloseTo(start.panX - 4 / scale);
  const moved = camera();
  fireEvent.keyDown(map, { key: "ArrowDown" });
  expect(camera().panX).toBeCloseTo(moved.panX);
  expect(camera().panY).toBeLessThan(moved.panY);
});

it("hands a pending card drag to two-finger zoom and resumes pan with the remaining finger", () => {
  const { stage, camera } = board();
  stage.setPointerCapture = vi.fn();
  stage.hasPointerCapture = () => false;
  const card = stage.querySelector<HTMLElement>(".atlas-node")!;
  const before = card.style.transform;
  const touch = (target: HTMLElement, type: string, pointerId: number, clientX: number) => {
    const event = new MouseEvent(type, { clientX, clientY: 300, bubbles: true });
    fireEvent(target, Object.assign(event, { pointerType: "touch", pointerId, isPrimary: pointerId === 1 }));
  };
  touch(card, "pointerdown", 1, 400);
  touch(stage, "pointermove", 1, 420);
  touch(stage, "pointerdown", 2, 620);
  touch(stage, "pointermove", 2, 720);
  expect(camera().scale).toBeCloseTo(1.5);
  const zoomed = camera();
  touch(stage, "pointerup", 1, 420);
  touch(stage, "pointermove", 2, 745);
  touch(stage, "pointerup", 2, 745);
  expect(camera().panX).toBeCloseTo(zoomed.panX + 25);
  expect(card.style.transform).toBe(before);
});

it("keeps both live and finished summaries legible without footers at overview zoom", () => {
  const { stage } = board([makeSnapshot("first", { status: "finished" }), makeSnapshot("last", { status: "running",
    dependencies: [{ taskId: "first", condition: "finished" }] })]);
  let previous = 1;
  for (const [scale, density] of [[.45, "compact"], [.6, "regular"], [1, "regular"], [1.3, "expanded"]] as const) {
    wheel(stage, { ctrlKey: true, deltaY: -100 * Math.log(scale / previous) / Math.log(1.12) });
    previous = scale;
    expect(stage.querySelectorAll(`.atlas-node[data-density="${density}"]`)).toHaveLength(2);
    expect(stage.querySelectorAll(".atlas-node .status-icon[viewBox='0 0 16 16']")).toHaveLength(2);
    expect(stage.querySelectorAll(".atlas-node .triage-title")).toHaveLength(2);
    expect(stage.querySelectorAll(".triage-footer")).toHaveLength(scale < .75 ? 0 : 2);
  }
});

it("uses the same directed lineage for cards and edges, cancelling pending hover on Escape", () => {
  const task = (id: string, from: string) => makeSnapshot(id, { dependencies: [{ taskId: from, condition: "finished" }] });
  const { stage } = board([makeSnapshot("root"), task("a", "root"), task("b", "a"), task("c", "b"), task("peer", "root")]);
  const source = stage.querySelector('[data-task-id="a"]')!;
  fireEvent.pointerEnter(source);
  fireEvent.keyDown(document, { key: "Escape" });
  act(() => vi.advanceTimersByTime(80));
  expect(stage.querySelector("[data-dimmed]")).toBeNull();
  fireEvent.pointerEnter(source);
  act(() => vi.advanceTimersByTime(80));
  expect(stage.querySelectorAll(".atlas-edge[data-highlighted]")).toHaveLength(3);
  expect(stage.querySelectorAll(".atlas-node[data-related]")).toHaveLength(3);
  expect(stage.querySelector(".atlas-node[data-dimmed]")?.getAttribute("data-task-id")).toBe("peer");
});

it("reaches the reading stops using the camera bar, including a fully framed phone card", () => {
  const { stage, camera, getByRole, container } = board();
  Object.defineProperty(stage, "clientWidth", { configurable: true, value: 390 });
  fireEvent.resize(window);
  const zoomOut = getByRole("button", { name: "Zoom out" });
  for (let i = 0; i < 6; i++) fireEvent.click(zoomOut);
  expect(camera().scale).toBe(.45);
  fireEvent.click(container.querySelector(".atlas-scale")!);
  const zoomIn = getByRole("button", { name: "Zoom in" });
  fireEvent.click(zoomIn);
  fireEvent.click(zoomIn);
  expect(camera().scale).toBe(1.3);
  const node = stage.querySelector<HTMLElement>(".atlas-node")!;
  expect(parseFloat(node.style.width) * camera().scale).toBeCloseTo(366);
  const x = parseFloat(node.style.transform.split("(")[1]);
  expect(x * camera().scale + camera().panX).toBeCloseTo(12);
});
