// @vitest-environment node

import { afterEach, expect, it } from "vitest";
import { canvasSelection, useWorkspaceStore } from "./useWorkspaceStore";

const state = useWorkspaceStore.getState;
afterEach(() => state().resetWorkspaceUi());

it("owns only one workbench and clears per-session navigation", () => {
  state().setLayoutMode("workers");
  state().openWorkersWorkbench("worker-a");
  expect(state().surface).toEqual({ kind: "workers", workerId: "worker-a" });
  state().openTaskWorkbench({ id: "task-1", origin: "By Worker", order: ["task-1"], stack: [] });
  expect(state().surface?.kind).toBe("task");
  expect(canvasSelection(state())).toBe("task-1");
  state().clearSelection();
  state().openOverlay("adminAccess");
  state().resetWorkspaceUi();
  expect(state()).toMatchObject({ layoutMode: "topology", surface: null, locatedTaskId: null });
});

it("locating a task keeps the canvas interactive", () => {
  state().openOverlay("list");
  state().locateTask("target");
  expect(state()).toMatchObject({ surface: null, locatedTaskId: "target" });
});

it("locating a task preserves the selected canvas projection", () => {
  state().setLayoutMode("workers");
  state().locateTask("target");
  expect(state()).toMatchObject({ layoutMode: "workers", surface: null, locatedTaskId: "target" });
});
