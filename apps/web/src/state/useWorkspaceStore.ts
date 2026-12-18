import { create } from "zustand";
import type { WorkspaceProjection } from "../model/workspaceMode";

export interface ReadingSession {
  readonly id: string;
  readonly origin: "Topology" | "Flow" | "Board" | "History" | "By Worker" | "List" | "Workers" | "Inbox" | "Chat";
  readonly order: readonly string[];
  readonly stack: readonly string[];
}

type Overlay = "inbox" | "chat" | "documents" | "roles" | "list" | "prompts" | "capabilities" | "spaces" | "adminAccess" | "shortcuts";
type Surface =
  | { kind: "inbox"; taskId?: string }
  | { kind: Exclude<Overlay, "inbox"> }
  | { kind: "task"; reading: ReadingSession }
  | { kind: "workers"; workerId: string | null; spaceId?: string };

interface WorkspaceState {
  layoutMode: WorkspaceProjection;
  surface: Surface | null;
  /** Locate highlights a card without opening a workbench or requesting its tree. */
  locatedTaskId: string | null;
  isolated: boolean;
  setIsolated: (isolated: boolean) => void;
  setLayoutMode: (layoutMode: WorkspaceProjection) => void;
  openTaskWorkbench: (reading: ReadingSession) => void;
  clearSelection: () => void;
  locateTask: (id: string) => void;
  openWorkersWorkbench: (workerId?: string, spaceId?: string) => void;
  openInbox: (taskId?: string) => void;
  openOverlay: (kind: Overlay) => void;
  closeSurface: () => void;
  resetWorkspaceUi: () => void;
}

export const canvasSelection = (state: WorkspaceState) =>
  state.surface?.kind === "task" ? state.surface.reading.id : state.locatedTaskId;

const initial = { surface: null, locatedTaskId: null, layoutMode: "topology", isolated: false } as const;

/** Exactly one top-level surface. Nested dialogs belong to their owning view. */
export const useWorkspaceStore = create<WorkspaceState>()((set) => ({
  ...initial,
  setIsolated: (isolated) => set({ isolated }),
  setLayoutMode: (layoutMode) =>
    set((state) => ({
      layoutMode,
      isolated: false,
      surface: state.surface?.kind === "list" ? null : state.surface,
    })),
  locateTask: (locatedTaskId) => set({ ...initial, locatedTaskId }),
  openTaskWorkbench: (reading) => set({ surface: { kind: "task", reading }, locatedTaskId: null }),
  clearSelection: () => set({ surface: null, locatedTaskId: null, isolated: false }),
  openWorkersWorkbench: (workerId, spaceId) =>
    set({ surface: { kind: "workers", workerId: workerId ?? null, spaceId }, locatedTaskId: null, isolated: false }),
  openInbox: (taskId) => set({ surface: { kind: "inbox", taskId } }),
  openOverlay: (kind) => set({ surface: kind === "inbox" ? { kind: "inbox" } : { kind } }),
  closeSurface: () => set({ surface: null }),
  resetWorkspaceUi: () => set(initial),
}));
