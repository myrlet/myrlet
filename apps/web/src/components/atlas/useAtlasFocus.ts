/**
 * Board focus: hover identity and the selected Task's relationship path.
 *
 * Hover is local feedback only — the card's own border and arrow change and
 * nothing else on the board moves. Selection holds the upstream/downstream
 * lineage that dims unrelated cards and emphasizes its edges.
 */

import { useMemo, useState } from "react";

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
  const subgraph = useMemo(
    () => (selectedTaskId === null ? null : computeConnectedSubgraph(selectedTaskId, edges)),
    [edges, selectedTaskId],
  );
  return { hoveredTaskId, setHoveredTaskId, subgraph };
}
