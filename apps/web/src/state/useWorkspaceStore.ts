import { create } from "zustand";
import { DEFAULT_GROUP, type ListGroup, type WorkspaceProjection } from "../model/workspaceMode";

export interface ReadingSession {
  readonly id: string;
  readonly origin: "Topology" | "History" | "List" | "Finder" | "Workers" | "Inbox";
  readonly order: readonly string[];
  readonly stack: readonly string[];
  readonly inbox?: { taskId?: string; messageId?: string };
}

type SettingsTarget = { targetKey?: string; returnRole?: string };

type Overlay = "preferences" | "workerApproval" | "metrics" | "inbox" | "chat" | "documents" | "roles" | "schedules" | "list" | "prompts" | "capabilities" | "spaces" | "adminAccess" | "webhooks" | "shortcuts";
type Surface =
  | { kind: "inbox"; taskId?: string; messageId?: string }
  | { kind: "chat" | "documents"; source?: { id: string; spaceId: string | null; term: string } }
  | ({ kind: Exclude<Overlay, "inbox" | "chat" | "documents"> } & SettingsTarget)
  | { kind: "task"; reading: ReadingSession }
  | { kind: "workers"; workerId: string | null; spaceId?: string };

export type SurfaceKind = Surface["kind"];

interface WorkspaceState {
  layoutMode: WorkspaceProjection;
  listGroup: ListGroup;
  slotsOpen: boolean;
  previewTask: string | null;
  editingDocument: boolean;
  documentsFullscreen: boolean;
  setListGroup: (group: ListGroup) => void;
  setSlotsOpen: (open: boolean) => void;
  setPreviewTask: (taskId: string | null) => void;
  setEditingDocument: (editing: boolean) => void;
  setDocumentsFullscreen: (fullscreen: boolean) => void;
  surface: Surface | null;
  /** Locate highlights a card without opening a workbench or requesting its tree. */
  locatedTaskId: string | null;
  isolated: boolean;
  setIsolated: (isolated: boolean) => void;
  setLayoutMode: (layoutMode: WorkspaceProjection) => void;
  openTaskWorkbench: (reading: ReadingSession) => void;
  clearSelection: () => void;
  clearLocation: () => void;
  locateTask: (id: string) => void;
  openWorkersWorkbench: (workerId?: string, spaceId?: string) => void;
  openInbox: (taskId?: string, messageId?: string) => void;
  openSource: (kind: "chat" | "documents", id: string, spaceId: string | null, term: string) => void;
  openOverlay: (kind: Overlay, target?: SettingsTarget) => void;
  closeSurface: () => void;
  resetWorkspaceUi: () => void;
}

export const canvasSelection = (state: WorkspaceState) =>
  state.surface?.kind === "task" ? state.surface.reading.id : state.locatedTaskId;

const initial = {
  surface: null,
  locatedTaskId: null,
  layoutMode: "topology",
  listGroup: DEFAULT_GROUP,
  slotsOpen: false,
  isolated: false,
  previewTask: null,
  editingDocument: false,
  documentsFullscreen: false,
} as const;

/** Exactly one top-level surface. Nested dialogs belong to their owning view. */
export const useWorkspaceStore = create<WorkspaceState>()((set) => ({
  ...initial,
  setListGroup: listGroup => set({ listGroup, slotsOpen: false }),
  setSlotsOpen: slotsOpen => set({ slotsOpen }),
  setPreviewTask: previewTask => set({ previewTask }),
  setEditingDocument: editingDocument => set({ editingDocument }),
  setDocumentsFullscreen: documentsFullscreen => set({ documentsFullscreen }),
  setIsolated: (isolated) => set({ isolated }),
  setLayoutMode: (layoutMode) =>
    set((state) => ({
      layoutMode,
      isolated: false,
      surface: state.surface?.kind === "list" ? null : state.surface,
    })),
  locateTask: (locatedTaskId) => set(state => ({
    surface: state.surface?.kind === "chat" ? state.surface : null,
    slotsOpen: false,
    locatedTaskId,
    isolated: false,
  })),
  openTaskWorkbench: (reading) => set({ surface: { kind: "task", reading }, locatedTaskId: null }),
  clearLocation: () => set({ locatedTaskId: null, isolated: false }),
  clearSelection: () => set({ surface: null, locatedTaskId: null, isolated: false }),
  openWorkersWorkbench: (workerId, spaceId) =>
    set({ surface: { kind: "workers", workerId: workerId ?? null, spaceId }, locatedTaskId: null, isolated: false }),
  openInbox: (taskId, messageId) => set({ surface: { kind: "inbox", taskId, messageId } }),
  openSource: (kind, id, spaceId, term) => set({ surface: { kind, source: { id, spaceId, term } } }),
  openOverlay: (kind, target) => set({ surface: { kind, ...target } }),
  closeSurface: () => set({ surface: null, previewTask: null, editingDocument: false, documentsFullscreen: false }),
  resetWorkspaceUi: () => set(initial),
}));
