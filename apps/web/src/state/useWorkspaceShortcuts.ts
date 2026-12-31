import { useEffect } from "react";
import type { WorkspaceProjection } from "../model/workspaceMode";
import { useWorkspaceStore } from "./useWorkspaceStore";

/** Base UI owns keys in overlays. The finder shortcut also toggles the open finder. */
export function useWorkspaceShortcuts({
  atlasRef, selectProjection,
  historyOpen,
  filterApplied,
  clearFilter,
  clearWorkspace,
}: {
  atlasRef: React.RefObject<{ resetZoom(): void; fit(): void; focusSelected(): void } | null>;
  selectProjection: (projection: WorkspaceProjection) => void;
  historyOpen: boolean;
  filterApplied: boolean;
  clearFilter: () => void;
  clearWorkspace: () => void;
}) {
  useEffect(() => {
    const handle = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      const state = useWorkspaceStore.getState();
      const finder =
        (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "k";
      if (finder && state.surface?.kind === "list") {
        event.preventDefault();
        state.closeSurface();
        return;
      }
      const inDrawer = state.surface?.kind === "inbox" || state.surface?.kind === "chat" || state.surface?.kind === "documents";
      if (finder && inDrawer && !document.querySelector('[aria-modal="true"]')) {
        event.preventDefault();
        if (state.editingDocument) return;
        state.openOverlay("list");
        return;
      }
      if (state.surface || document.querySelector('[role="dialog"], [role="menu"]')) return;
      if (finder) {
        event.preventDefault();
        state.openOverlay("list");
        return;
      }
      if (historyOpen && event.key !== "?") return;
      if (event.key === "Escape") {
        if (filterApplied) clearFilter();
        else if (state.locatedTaskId) clearWorkspace();
        return;
      }
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      if (
        event.target instanceof HTMLElement &&
        (event.target.isContentEditable || event.target.closest("input,textarea,select"))
      )
        return;
      switch (event.key) {
        case "?":
          state.openOverlay("shortcuts");
          break;
        case "1":
          selectProjection("topology");
          break;
        case "2":
          selectProjection("list");
          break;
        case "0":
          atlasRef.current?.resetZoom();
          break;
        case "f":
          atlasRef.current?.fit();
          break;
        case "F":
          if (state.locatedTaskId) atlasRef.current?.focusSelected();
          break;
        default:
          return;
      }
      event.preventDefault();
    };
    document.addEventListener("keydown", handle);
    return () => document.removeEventListener("keydown", handle);
  }, [atlasRef, selectProjection, clearFilter, clearWorkspace, filterApplied, historyOpen]);
}
