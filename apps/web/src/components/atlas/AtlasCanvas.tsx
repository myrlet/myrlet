/**
 * Board stage: the transformed world layer, its relationship edges, and Task
 * cards, plus whatever overlays the board places on top.
 *
 * Pure rendering around one pan/zoom transform plus the pointer handlers that
 * turn presses into canvas pan and card drags. All data arrives derived, grouped
 * by the concern it belongs to.
 */

import type { CSSProperties, PointerEvent as ReactPointerEvent, ReactNode, RefObject } from "react";

import { AtlasCardLayer } from "./AtlasCardLayer";
import { AtlasEdgeLayer } from "./AtlasEdges";
import type { AtlasCardMetrics } from "./atlasProjection";
import type { AtlasDensity, AtlasLod } from "./atlasViewport";
import type { AtlasEdge, AtlasLayout, AtlasPosition, AtlasSubgraph, AtlasView } from "../workAtlasLayout";
import type { WorkerRecord } from "../../api/types";

/** What the camera currently shows. */
interface AtlasFrame {
  readonly view: AtlasView;
  readonly panning: boolean;
  readonly animating?: boolean;
  readonly lod?: AtlasLod;
}

/** Everything computed from Tasks, Workers, and persisted offsets. */
interface AtlasModelView {
  readonly layout: AtlasLayout;
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly edges: readonly AtlasEdge[];
  readonly workerById: ReadonlyMap<string, WorkerRecord>;
  readonly density: AtlasDensity;
  readonly cardMetrics?: AtlasCardMetrics;
  /** Cards that match no active filter, muted in place (`dim` mode). */
  readonly filteredOutIds: ReadonlySet<string> | null;
  /** The selected Task and its one-hop relations stay at full contrast. */
  readonly relationTaskIds: ReadonlySet<string>;
  readonly selectedTaskId: string | null;
}

/** Hover, selection, and the highlighted relationship path. */
interface AtlasFocusView {
  readonly selectedTaskId: string | null;
  readonly hoveredTaskId: string | null;
  readonly subgraph: AtlasSubgraph | null;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelectTask: (taskId: string) => void;
}

/** Pointer gestures that move the camera or a card. */
interface AtlasInteraction {
  readonly draggingTaskId: string | null;
  readonly onPointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onPointerMove: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onPointerUp: (event: ReactPointerEvent<HTMLElement>, clearSelection: boolean) => void;
}

interface AtlasCanvasProps {
  readonly stageRef: RefObject<HTMLElement | null>;
  readonly frame: AtlasFrame;
  readonly model: AtlasModelView;
  readonly focus: AtlasFocusView;
  readonly interaction: AtlasInteraction;
  readonly empty: ReactNode;
  /** World-space decoration drawn under the cards (group frames). */
  readonly overlays?: ReactNode;
  readonly children?: ReactNode;
  /**
   * A stage too narrow for the world renders this scrollable stand-in instead,
   * keeping the measured host node (and its ResizeObserver) in place.
   */
  readonly compactContent?: ReactNode;
}

export function AtlasCanvas({
  stageRef,
  frame,
  model,
  focus,
  interaction,
  empty,
  overlays,
  children,
  compactContent,
}: AtlasCanvasProps) {
  const { view, panning, animating = false, lod = "standard" } = frame;
  const compact = compactContent !== undefined;
  const summaryOnly = view.scale < 0.75;
  const { layout, positions, edges, workerById, density, cardMetrics, filteredOutIds, relationTaskIds, selectedTaskId } = model;
  return (
    <section
      ref={stageRef}
      className={compact ? "atlas-stage atlas-stage-compact" : "atlas-stage"}
      aria-label={compact ? "Task relationships" : "Dependency graph canvas"}
      data-panning={compact ? undefined : panning}
      data-lod={lod}
      data-low-zoom={summaryOnly || undefined}
      onPointerDown={compact ? undefined : interaction.onPointerDown}
      onPointerMove={compact ? undefined : interaction.onPointerMove}
      onPointerUp={compact ? undefined : (event) => interaction.onPointerUp(event, true)}
      onPointerCancel={compact ? undefined : (event) => interaction.onPointerUp(event, false)}
      style={
        compact
          ? undefined
          : { touchAction: "none", userSelect: "none", cursor: panning ? "grabbing" : "grab" }
      }
    >
      {empty}
      {compact ? (
        compactContent
      ) : layout.nodes.length === 0 ? null : (
        <div
          className="atlas-world"
          data-animating={animating && !panning ? "true" : undefined}
          style={
            {
              position: "absolute",
              left: 0,
              top: 0,
              width: layout.width,
              height: layout.height,
              transformOrigin: "0 0",
              transform: `translate(${view.panX}px, ${view.panY}px) scale(${view.scale})`,
              "--atlas-zoom": view.scale,
            } as CSSProperties
          }
        >
          {overlays}
          <AtlasEdgeLayer width={layout.width} height={layout.height} edges={edges} subgraph={focus.subgraph} />
          <AtlasCardLayer
            summaryOnly={summaryOnly}
            nodes={layout.nodes}
            positions={positions}
            selectedTaskId={focus.selectedTaskId}
            hoveredTaskId={focus.hoveredTaskId}
            draggingTaskId={interaction.draggingTaskId}
            filteredOutIds={filteredOutIds}
            workerByWorkerId={workerById}
            relationTaskIds={relationTaskIds}
            focusedTaskId={focus.hoveredTaskId ?? selectedTaskId}
            density={density}
            cardMetrics={cardMetrics}
            onHover={focus.onHover}
            onSelectTask={focus.onSelectTask}
          />
        </div>
      )}
      {children}
    </section>
  );
}
