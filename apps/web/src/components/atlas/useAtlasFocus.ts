import { useMemo, useState, useEffect } from "react";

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
): UseAtlasFocusResult {
  const [hoveredTaskId, setHoveredTaskId] = useState<string | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  useEffect(() => {
    if (!pending) return;
    const timer = window.setTimeout(() => setHoveredTaskId(pending), 80);
    return () => window.clearTimeout(timer);
  }, [pending]);
  const focused = hoveredTaskId ?? selectedTaskId;
  const subgraph = useMemo(
    () => (focused === null ? null : computeConnectedSubgraph(focused, edges)),
    [edges, focused],
  );
  return { hoveredTaskId, setHoveredTaskId(id) { setPending(id); if (!id) setHoveredTaskId(null); }, subgraph };
}
