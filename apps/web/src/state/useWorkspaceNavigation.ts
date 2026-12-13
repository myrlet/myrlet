import { useCallback } from "react";
import { useWorkspaceStore, type ReadingSession } from "./useWorkspaceStore";

/** Open and request together. Locating a canvas card never starts a detail read. */
export function useWorkspaceNavigation(select: (id: string | null) => Promise<void>) {
  const reading = useWorkspaceStore((s) => (s.surface?.kind === "task" ? s.surface.reading : null));
  const show = useWorkspaceStore((s) => s.openTaskWorkbench);
  const clear = useWorkspaceStore((s) => s.clearSelection);
  const read = useCallback(
    (next: ReadingSession) => {
      show(next);
      void select(next.id);
    },
    [show, select],
  );
  const open = useCallback(
    (id: string, origin: ReadingSession["origin"], order: readonly string[] = [id]) => {
      read({ id, origin, order, stack: [] });
    },
    [read],
  );
  const clearSelection = useCallback(() => {
    clear();
    void select(null);
  }, [clear, select]);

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
  return { reading, index, open, back, step, related, clearSelection };
}
