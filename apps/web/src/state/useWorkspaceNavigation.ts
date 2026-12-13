import { useWorkspaceStore } from "./useWorkspaceStore";
import { useCallback, useState } from "react";

export type Origin = "Topology" | "History" | "By Worker" | "List";
interface ReadingSession {
  origin: Origin;
  order: readonly string[];
  stack: readonly string[];
}

/** Freeze the visible order on entry. Live updates refresh facts, never the operator's place. */
export function useWorkspaceNavigation(selectedId: string | null, select: (id: string | null) => Promise<void>) {
  const show = useWorkspaceStore((state) => state.openTaskWorkbench);
  const close = useWorkspaceStore((state) => state.closeTaskWorkbench);
  const read = useCallback(
    (id: string) => {
      show(id);
      void select(id);
    },
    [show, select],
  );
  const [reading, setReading] = useState<ReadingSession | null>(null);
  const [flyToTaskId, setFlyToTaskId] = useState<string | null>(null);
  const open = useCallback(
    (id: string, origin: Origin, order: readonly string[] = [id]) => {
      setReading({ origin, order, stack: [] });
      read(id);
    },
    [read],
  );
  const clearSelection = useCallback(() => {
    close();
    setReading(null);
    void select(null);
  }, [close, select]);
  function related(id: string) {
    if (!reading || !selectedId || id === selectedId) return;
    setReading({ ...reading, stack: [...reading.stack, selectedId] });
    read(id);
  }
  function back() {
    const previous = reading?.stack.at(-1);
    if (!reading || !previous) return;
    setReading({ ...reading, stack: reading.stack.slice(0, -1) });
    read(previous);
  }
  const index = reading?.order.indexOf(selectedId ?? "") ?? -1;
  function step(delta: number) {
    if (!reading || index < 0) return;
    const id = reading.order[index + delta];
    if (id) read(id);
  }
  return { reading, index, open, back, step, related, clearSelection, flyToTaskId, setFlyToTaskId };
}
