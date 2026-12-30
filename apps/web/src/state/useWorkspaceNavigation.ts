import { useCallback, useEffect, useRef } from "react";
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
    if (reading?.origin === "Workers") openWorkers();
    else if (reading?.origin === "Inbox") openInbox(reading.inbox?.taskId, reading.inbox?.messageId);
    else clear();
    selectOnce(null);
  }, [clear, openInbox, openWorkers, reading?.origin, reading?.inbox, selectOnce]);

  // The labelled Back button returns to the finder. Dismiss still exits to
  // the canvas and restores focus to the Search trigger.
  function returnToOrigin() {
    if (reading?.origin !== "Finder") return clearSelection();
    openOverlay("list");
    selectOnce(null);
  }

  // Preserve entry order across Snapshot refreshes and relation jumps.
  const index = reading ? reading.order.indexOf(reading.id) : -1;
  function related(id: string) {
    if (reading && id !== reading.id) read({ ...reading, id, stack: [...reading.stack, reading.id] });
  }
  function back() {
    const id = reading?.stack.at(-1);
    if (reading && id) read({ ...reading, id, stack: reading.stack.slice(0, -1) });
  }
  function step(delta: number) {
    if (!reading || index < 0) return;
    const id = reading.order[index + delta];
    if (id) read({ ...reading, id });
  }
  return { reading, index, open, back, step, related, clearSelection, returnToOrigin };
}
