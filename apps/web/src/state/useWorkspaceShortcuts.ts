import { useEffect } from "react";
import type { TaskGraphControls } from "../components/TaskGraphView";
import { useWorkspaceStore } from "./useWorkspaceStore";

/** Base UI owns keys in overlays. The finder shortcut also toggles the open finder. */
export function useWorkspaceShortcuts({
  atlasRef,
  filterApplied,
  clearFilter,
  clearWorkspace,
}: {
  atlasRef: React.RefObject<TaskGraphControls | null>;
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
      if (finder && state.mode === "list") {
        event.preventDefault();
        state.setMode("board");
        return;
      }
      if (document.querySelector('[role="dialog"], [role="menu"]')) return;
      if (finder) {
        event.preventDefault();
        state.setMode("list");
        return;
      }
      if (event.key === "Escape") {
        if (filterApplied) clearFilter();
        else if (state.selectedTaskId) clearWorkspace();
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
          state.setOverlay("shortcutsOpen", true);
          break;
        case "0":
          atlasRef.current?.resetZoom();
          break;
        case "f":
          atlasRef.current?.fit();
          break;
        case "F":
          if (state.selectedTaskId) atlasRef.current?.focusSelected();
          break;
        default:
          return;
      }
      event.preventDefault();
    };
    document.addEventListener("keydown", handle);
    return () => document.removeEventListener("keydown", handle);
  }, [atlasRef, clearFilter, clearWorkspace, filterApplied]);
}
