import { useMemo, useState } from "react";
import { dependencyPeersOf } from "../../model/taskDependencyHighlight";
import { buildTaskRelationIndex, relatedTaskIds } from "../../model/taskRelations";
import { useDispatchFacts } from "../../state/DispatchContext";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { TaskGraphViewProps } from "../TaskGraphView";
import { computeConnectedSubgraph, type AtlasEdge } from "../workAtlasLayout";
import { useAtlasFocus } from "./useAtlasFocus";

export function useAtlasHighlights(
  { allTasks, relationIndex }: TaskGraphViewProps,
  edges: readonly AtlasEdge[],
  selectedTaskId: string | null,
  isolated: boolean,
) {
  const overlayOpen = useWorkspaceStore(state => !!state.surface && !["chat", "documents", "inbox"].includes(state.surface.kind));
  const [keyboardTask, setKeyboardTask] = useState<string | null>(null);
  const { hoveredTaskId, setHoveredTaskId, subgraph } = useAtlasFocus(edges, selectedTaskId, keyboardTask);
  const { prs } = useDispatchFacts();
  const graph = useMemo(() => relationIndex ?? buildTaskRelationIndex(allTasks), [relationIndex, allTasks]);
  const relatedIds = useMemo(() => {
    const id = hoveredTaskId ?? keyboardTask ?? selectedTaskId;
    const ids = new Set(relatedTaskIds(graph, id));
    if (!id) return ids;
    const peers = dependencyPeersOf(id, allTasks);
    for (const peer of [...peers.upstream, ...peers.downstream]) ids.add(peer);
    const keys = prs.get(id);
    if (keys?.length) for (const [other, links] of prs) if (links.some(link => keys.includes(link))) ids.add(other);
    return ids;
  }, [graph, selectedTaskId, hoveredTaskId, keyboardTask, allTasks, prs]);
  /* Isolation is the same lineage computation as hover, held for a selection. */
  const isolateSubgraph = useMemo(
    () => isolated && selectedTaskId ? computeConnectedSubgraph(selectedTaskId, edges) : null,
    [edges, isolated, selectedTaskId],
  );
  const activeSubgraph = isolateSubgraph ?? subgraph;

  return {
    overlayOpen, keyboardTask, setKeyboardTask, hoveredTaskId, setHoveredTaskId,
    relatedIds, isolateSubgraph, activeSubgraph,
  };
}
