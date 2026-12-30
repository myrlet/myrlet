import { useCallback, useEffect, useMemo, useRef } from "react";
import { useWorkspaceStore, type ReadingSession } from "./useWorkspaceStore";

/** Open and request together. Locating a canvas card never starts a detail read. */
export function useWorkspaceNavigation(select: (id: string | null) => Promise<void>) {
  const reading = useWorkspaceStore((s) => (s.surface?.kind === "task" ? s.surface.reading : null));
  const selectedIdRef = useRef<string | null>(reading?.id ?? null);
  const selectOnce = useCallback(
    (id: string | null) => {
      if (selectedIdRef.current === id) return;
      selectedIdRef.current = id;
      void select(id);
    },
    [select],
  );
  useEffect(() => {
    const nextId = reading?.id ?? null;
    if (selectedIdRef.current !== null && nextId === null) {
      selectOnce(null);
    }
  }, [reading?.id, selectOnce]);
  const show = useWorkspaceStore((s) => s.openTaskWorkbench);
  const clear = useWorkspaceStore((s) => s.clearSelection);
  const openWorkers = useWorkspaceStore((s) => s.openWorkersWorkbench);
  const openInbox = useWorkspaceStore((s) => s.openInbox);
  const openOverlay = useWorkspaceStore((s) => s.openOverlay);
  const read = useCallback(
    (next: ReadingSession) => {
      show(next);
      selectedIdRef.current = next.id;
      void select(next.id);
    },
    [show, select],
  );
  const open = useCallback(
    (id: string, origin: ReadingSession["origin"], order: readonly string[] = [id]) => {
      const { surface } = useWorkspaceStore.getState();
      const inbox = origin === "Inbox" && surface?.kind === "inbox" ? surface : undefined;
      read({ id, origin, order, stack: [], inbox });
    },
    [read],
  );
  const clearSelection = useCallback(() => {
    const current = useWorkspaceStore.getState().surface;
    const active = current?.kind === "task" ? current.reading : null;
    if (active?.origin === "Workers") openWorkers();
    else if (active?.origin === "Inbox") openInbox(active.inbox?.taskId, active.inbox?.messageId);
    else clear();
    selectOnce(null);
  }, [clear, openInbox, openWorkers, selectOnce]);

  // The labelled Back button returns to the finder. Dismiss still exits to
  // the canvas and restores focus to the Search trigger.
  const returnToOrigin = useCallback(() => {
    const current = useWorkspaceStore.getState().surface;
    const active = current?.kind === "task" ? current.reading : null;
    if (active?.origin !== "Finder") return clearSelection();
    openOverlay("list");
    selectOnce(null);
  }, [clearSelection, openOverlay, selectOnce]);

  // Preserve entry order across Snapshot refreshes and relation jumps.
  const index = reading ? reading.order.indexOf(reading.id) : -1;
  const related = useCallback((id: string) => {
    const current = useWorkspaceStore.getState().surface;
    const active = current?.kind === "task" ? current.reading : null;
    if (active && id !== active.id) read({ ...active, id, stack: [...active.stack, active.id] });
  }, [read]);
  const back = useCallback(() => {
    const current = useWorkspaceStore.getState().surface;
    const active = current?.kind === "task" ? current.reading : null;
    const id = active?.stack.at(-1);
    if (active && id) read({ ...active, id, stack: active.stack.slice(0, -1) });
  }, [read]);
  const step = useCallback((delta: number) => {
    const current = useWorkspaceStore.getState().surface;
    const active = current?.kind === "task" ? current.reading : null;
    if (!active) return;
    const pos = active.order.indexOf(active.id);
    if (pos < 0) return;
    const id = active.order[pos + delta];
    if (id) read({ ...active, id });
  }, [read]);
  return useMemo(
    () => ({ reading, index, open, back, step, related, clearSelection, returnToOrigin }),
    [reading, index, open, back, step, related, clearSelection, returnToOrigin],
  );
}
