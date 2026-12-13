import { create } from "zustand";
import type { WorkspaceMode, WorkspaceProjection } from "../model/workspaceMode";

type Overlay = "promptsOpen" | "capabilitiesOpen" | "adminAccessOpen" | "shortcutsOpen";
interface WorkspaceState extends Record<Overlay, boolean> {
  layoutMode: WorkspaceProjection;
  mode: WorkspaceMode;
  selectedTaskId: string | null;
  taskWorkbenchOpen: boolean;
  selectedWorkerId: string | null;
  workersWorkbenchOpen: boolean;
  isolated: boolean;
  setIsolated: (isolated: boolean) => void;
  setMode: (mode: WorkspaceMode) => void;
  setLayoutMode: (layoutMode: WorkspaceProjection) => void;
  openTaskWorkbench: (id: string) => void;
  closeTaskWorkbench: () => void;
  locateTask: (id: string) => void;
  openWorkersWorkbench: (id?: string) => void;
  selectWorker: (id: string | null) => void;
  closeWorkersWorkbench: () => void;
  setOverlay: (key: Overlay, open: boolean) => void;
  resetWorkspaceUi: () => void;
}
const overlays = { promptsOpen: false, capabilitiesOpen: false, adminAccessOpen: false, shortcutsOpen: false };
const closed = {
  ...overlays,
  selectedTaskId: null,
  taskWorkbenchOpen: false,
  selectedWorkerId: null,
  workersWorkbenchOpen: false,
};
const initial = { ...closed, layoutMode: "topology", mode: "board", isolated: false } as const;

/** Session-scoped navigation only. Hub snapshots, reads and credentials stay in useHub. */
export const useWorkspaceStore = create<WorkspaceState>()((set) => ({
  ...initial,
  setMode: (mode) => set({ mode }),
  setIsolated: (isolated) => set({ isolated }),
  setLayoutMode: (layoutMode) => set({ layoutMode, mode: "board", isolated: false }),
  locateTask: (id) => set({ selectedTaskId: id, taskWorkbenchOpen: false, mode: "board" }),
  openTaskWorkbench: (id) => set({ ...closed, selectedTaskId: id, taskWorkbenchOpen: true, mode: "board" }),
  closeTaskWorkbench: () => set({ selectedTaskId: null, taskWorkbenchOpen: false }),
  openWorkersWorkbench: (id) =>
    set({ ...closed, selectedWorkerId: id ?? null, workersWorkbenchOpen: true, mode: "board" }),
  selectWorker: (selectedWorkerId) => set({ selectedWorkerId }),
  closeWorkersWorkbench: () => set({ selectedWorkerId: null, workersWorkbenchOpen: false }),
  setOverlay: (key, open) => set(open ? { ...overlays, [key]: true, mode: "board" } : { [key]: false }),
  resetWorkspaceUi: () => set(initial),
}));
