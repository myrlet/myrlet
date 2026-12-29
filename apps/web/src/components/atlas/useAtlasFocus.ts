import { useCallback, useEffect, useMemo, useState } from "react";

import type { AtlasEdge, AtlasSubgraph } from "../workAtlasLayout";
import { computeConnectedSubgraph } from "../workAtlasLayout";

interface UseAtlasFocusResult {
  readonly hoveredTaskId: string | null;
  readonly setHoveredTaskId: (taskId: string | null) => void;
  /** The selected Task's lineage; `null` leaves the whole board at full strength. */
  readonly subgraph: AtlasSubgraph | null;
}

export function useAtlasFocus(
  edges: readonly AtlasEdge[],
  selectedTaskId: string | null,
  keyboardTask: string | null,
): UseAtlasFocusResult {
  const [hoveredTaskId, setHoveredTaskIdState] = useState<string | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  useEffect(() => {
    if (!pending) return;
    const timer = window.setTimeout(() => setHoveredTaskIdState(pending), 80);
    const cancel = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setPending(null);
        setHoveredTaskIdState(null);
      }
    };
    document.addEventListener("keydown", cancel);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("keydown", cancel);
    };
  }, [pending]);
  const inspected = keyboardTask ?? hoveredTaskId;
  const focused = inspected ?? selectedTaskId;
  const subgraph = useMemo(
    () => (focused === null ? null : computeConnectedSubgraph(focused, edges)),
    [edges, focused],
  );
  const setHoveredTaskId = useCallback((id: string | null) => {
    setPending(id);
    if (!id) setHoveredTaskIdState(null);
  }, []);
  return useMemo(
    () => ({ hoveredTaskId: inspected, setHoveredTaskId, subgraph }),
    [inspected, setHoveredTaskId, subgraph],
  );
}
