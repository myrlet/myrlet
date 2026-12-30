import { useCallback, useMemo, useRef, useState } from "react";
import { isTaskArchived } from "../../model/taskFilters";
import { partitionTopologyTasks } from "../../model/topologyPartition";
import type { WorkspaceProjection } from "../../model/workspaceMode";
import type { useWorkspaceModel } from "../../state/useWorkspaceModel";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { LAST_VIEW_KEY } from "./useWorkspaceUrl";

/** A manual History choice belongs to its Space; an empty canvas can open it implicitly. */
export function useWorkspaceHistory(
  model: ReturnType<typeof useWorkspaceModel>,
  projection: WorkspaceProjection,
  setProjection: (next: WorkspaceProjection) => void,
  closeSurface: () => void,
) {
  const { currentSpace } = model;
  const workspaceRef = useRef<HTMLDivElement>(null);
  const [historyChoice, setHistoryChoice] = useState<{ space: string | null; open: boolean }>();
  const history = useMemo(
    () => (projection === "list" ? partitionTopologyTasks(model.scopedTasks, "list") : model.topology),
    [projection, model.scopedTasks, model.topology],
  );
  const standaloneHistoryCount = history.standaloneFinished.length + history.standaloneCancelled.length;
  const historyOnly = standaloneHistoryCount > 0 && (projection === "list"
    ? model.scopedTasks.every(isTaskArchived)
    : history.canvasTasks.length === 0);
  const historyOpen = standaloneHistoryCount > 0 &&
    (historyChoice?.space === currentSpace ? historyChoice.open : historyOnly);
  const historyChosenOpen = historyChoice?.space === currentSpace && historyChoice.open;
  const returnFromInbox = useCallback(() => {
    if (!historyOpen) return;
    const ledger = workspaceRef.current?.querySelector(".history-ledger-drawer");
    const target = ledger?.querySelector<HTMLElement>(".history-ledger-row[data-returned]") ??
      ledger?.querySelector<HTMLElement>('input[type="search"], .history-ledger-row');
    target?.focus({ preventScroll: true });
  }, [historyOpen]);
  const setHistoryOpen = useCallback(
    (open: boolean) => setHistoryChoice({ space: currentSpace, open }),
    [currentSpace],
  );
  const selectProjection = useCallback(
    (next: WorkspaceProjection) => {
      try {
        window.localStorage.setItem(LAST_VIEW_KEY, next);
      } catch {
        // Storage is best-effort.
      }
      const { layoutMode: current, surface } = useWorkspaceStore.getState();
      if (historyChosenOpen) setHistoryChoice({ space: currentSpace, open: false });
      else if (surface?.kind === "documents") closeSurface();
      if (current !== next) setProjection(next);
    },
    [closeSurface, setProjection, currentSpace, historyChosenOpen],
  );
  return { workspaceRef, history, historyOnly, historyOpen, setHistoryOpen, returnFromInbox, selectProjection };
}
