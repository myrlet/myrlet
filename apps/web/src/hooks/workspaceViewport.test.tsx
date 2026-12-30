import { act, cleanup, fireEvent, render, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { densityFor } from "../components/atlas/atlasViewport";
import { useAtlasCameraActions } from "../components/atlas/useAtlasCameraActions";
import { useAtlasViewport } from "../components/atlas/useAtlasViewport";
import { HistoryResize } from "../components/workspace/HistoryResize";
import { useWorkspaceHistory } from "../components/workspace/useWorkspaceHistory";
import { useWorkspaceModel } from "../state/useWorkspaceModel";
import { stageSize } from "../test/atlas";
import { makeSnapshot } from "../test/fixtures";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("steps both ways across inclusive regular zoom stops without losing manual zoom to History", () => {
  const stageRef = { current: document.createElement("div") };
  stageSize(stageRef.current);
  const metrics = { width: 320, standardHeight: 192, compactHeight: 176 };
  const { result, rerender } = renderHook((height: number) => {
    const viewport = { width: 1200, height };
    const camera = useAtlasViewport({
      viewport, stageRef, metrics, layoutReady: true, scopeKey: "alpha",
      bounds: { minX: 0, minY: 0, width: 2000, height: 1200 },
      anchors: [], positions: new Map(), selectedTaskId: null,
    });
    const actions = useAtlasCameraActions(camera, stageRef, viewport, metrics);
    return { ...actions, zoomTo: camera.zoomTo, scale: camera.view.scale, density: densityFor(camera.view.scale) };
  }, { initialProps: 800 });

  act(() => result.current.zoomTo(() => .55));
  act(result.current.zoomOut);
  expect(result.current.density).toBe("compact");
  act(result.current.zoomIn);
  expect(result.current).toMatchObject({ scale: .55, density: "regular" });
  act(() => result.current.zoomTo(() => 1.15));
  act(result.current.zoomIn);
  expect(result.current.density).toBe("expanded");
  act(result.current.zoomOut);
  rerender(320);
  expect(result.current).toMatchObject({ scale: 1.15, density: "regular" });
});

it.each([
  { height: 800, historyMax: 520, splitMax: 480 },
  { height: 270, historyMax: 120, splitMax: 120 },
])("bounds automatic and manual History on a $height px stage", ({ height, historyMax, splitMax }) => {
  vi.stubGlobal("innerHeight", height);
  const done = makeSnapshot("done", { status: "finished" });
  function Dock({ live }: { live: boolean }) {
    const tasks = live ? [done, makeSnapshot("active", { status: "running" })] : [done];
    const model = useWorkspaceModel({ tasks, workers: [], catalog: null });
    const { history, historyOpen, setHistoryOpen } = useWorkspaceHistory(model, "topology", vi.fn(), vi.fn());
    return <HistoryResize open={historyOpen} historyOnly={!history.canvasTasks.length}
      controls="history" onToggle={() => setHistoryOpen(!historyOpen)} />;
  }
  const { getByRole, rerender } = render(<Dock live={false} />);
  const handle = getByRole("separator");
  const size = () => Number(handle.getAttribute("aria-valuenow"));
  expect(size()).toBe(historyMax);
  rerender(<Dock live />);
  expect(size()).toBe(40);
  fireEvent.keyDown(handle, { key: "End" });
  fireEvent.keyDown(handle, { key: "ArrowUp" });
  expect(size()).toBe(splitMax);
  expect(handle.parentElement?.style.getPropertyValue("--history-height")).toBe(`${splitMax}px`);
});
