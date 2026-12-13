import { afterEach, expect, it } from "vitest";
import { useWorkspaceStore } from "./useWorkspaceStore";

const state = useWorkspaceStore.getState;
afterEach(() => state().resetWorkspaceUi());

it("owns only one workbench and clears per-session navigation", () => {
  state().setLayoutMode("workers");
  state().openWorkersWorkbench("worker-a");
  expect(state()).toMatchObject({ workersWorkbenchOpen: true, selectedWorkerId: "worker-a" });
  state().openTaskWorkbench("task-1");
  expect(state()).toMatchObject({
    workersWorkbenchOpen: false,
    selectedWorkerId: null,
    selectedTaskId: "task-1",
    taskWorkbenchOpen: true,
  });
  state().closeTaskWorkbench();
  state().setOverlay("adminAccessOpen", true);
  state().resetWorkspaceUi();
  expect(state()).toMatchObject({
    layoutMode: "topology",
    mode: "board",
    taskWorkbenchOpen: false,
    selectedTaskId: null,
    adminAccessOpen: false,
  });
});

it("locating a task keeps the canvas interactive", () => {
  state().setMode("list");
  state().locateTask("target");
  expect(state()).toMatchObject({ mode: "board", selectedTaskId: "target", taskWorkbenchOpen: false });
});
