/**
 * Board stage: the transformed world layer, its relationship edges, and Task
 * cards, plus whatever overlays the board places on top.
 *
 * Pure rendering around one pan/zoom transform plus the pointer handlers that
 * turn presses into canvas pan and card drags. All data arrives derived, grouped
 * by the concern it belongs to.
 */

import { useCallback, useLayoutEffect, useRef } from "react";
import type { CSSProperties, PointerEvent as ReactPointerEvent, ReactNode, RefObject } from "react";

import { AtlasCardLayer } from "./AtlasCardLayer";
import { AtlasEdgeLayer, AtlasEdgeMarkers } from "./AtlasEdges";
import type { AtlasCardMetrics } from "./atlasProjection";
import { focusPan, SUMMARY_THRESHOLD, type AtlasDensity } from "./atlasViewport";
import { NODE_HEIGHT } from "../workAtlasLayout";
import type { AtlasEdge, AtlasLayout, AtlasPosition, AtlasSubgraph, AtlasView } from "../workAtlasLayout";
import type { WorkerRecord } from "../../api/types";

const ignoreHover = () => {};

/** What the camera currently shows. */
interface AtlasFrame {
  readonly view: AtlasView;
  readonly panning: boolean;
  readonly animating?: boolean;
}

/** Everything computed from Tasks, Workers, and persisted offsets. */
interface AtlasModelView {
  readonly layout: AtlasLayout;
  readonly width: number;
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly edges: readonly AtlasEdge[];
  readonly workerById: ReadonlyMap<string, WorkerRecord>;
  readonly density: AtlasDensity;
  readonly cardMetrics?: AtlasCardMetrics;
  /** Cards that match no active filter, muted in place (`dim` mode). */
  readonly filteredOutIds: ReadonlySet<string> | null;
  /** The selected Task and its lineage stay at full contrast. */
  readonly relationTaskIds: ReadonlySet<string>;
}

/** Hover, selection, and the highlighted relationship path. */
interface AtlasFocusView {
  readonly overlayOpen: boolean;
  readonly selectedTaskId: string | null;
  readonly hoveredTaskId: string | null;
  readonly subgraph: AtlasSubgraph | null;
  readonly onZoom: (id: string, x: number, y: number) => void;
  readonly zoomedId: string | null;
  readonly onFit: () => void;
  readonly onHover: (taskId: string | null) => void;
  readonly onKeyboardTask: (taskId: string | null) => void;
  readonly onReveal: (dx: number, dy: number) => void;
  readonly onSelectTask: (taskId: string) => void;
}

/** Pointer gestures that move the camera or a card. */
interface AtlasInteraction {
  readonly draggingTaskId: string | null;
  readonly onPointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onPointerMove: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onPointerUp: (event: ReactPointerEvent<HTMLElement>, commit: boolean) => void;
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
  /** Optional reading mode shares the same measured host and camera. */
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
  const { view, panning, animating = false } = frame;
  const compact = compactContent !== undefined;
  const summaryOnly = view.scale < SUMMARY_THRESHOLD;
  const suspendHover = focus.overlayOpen || panning || !!interaction.draggingTaskId;
  const { onHover } = focus;
  // Pointer capture changes hover handling, not the props of every card.
  const hover = useRef(onHover);
  useLayoutEffect(() => {
    hover.current = suspendHover ? ignoreHover : onHover;
    if (suspendHover) onHover(null);
  }, [suspendHover, onHover]);
  const handleHover = useCallback((id: string | null) => hover.current(id), []);
  const { layout, positions, edges, workerById, density, cardMetrics, filteredOutIds, relationTaskIds } = model;
  const tileHeight = (cardMetrics?.standardHeight ?? NODE_HEIGHT) * view.scale;
  const tileSize = !cardMetrics || density !== "expanded" ? undefined : tileHeight >= 300 ? "large" : "medium";
  return (
    <section
      ref={stageRef}
      tabIndex={-1}
      className={compact ? "atlas-stage atlas-stage-compact" : "atlas-stage"}
      aria-label={compact ? "Task relationships" : "Dependency graph canvas"}
      data-panning={compact ? undefined : panning}
      data-tiled={!!cardMetrics || undefined}
      data-low-zoom={(!compact && summaryOnly) || undefined}
      data-dense={view.scale < 0.62 || undefined}
      data-overview={view.scale < .25 ? "fit" : view.scale < .4 ? "small" : undefined}
      onFocus={compact ? undefined : event => {
        const control = event.target;
        if (!control.matches(":focus-visible") || !event.currentTarget.contains(control)) return;
        const card = control.closest<HTMLElement>(".atlas-node");
        const target = card ?? control.closest<HTMLElement>(".atlas-group-toggle");
        if (!target) return;
        focus.onKeyboardTask(card?.dataset.taskId ?? null);
        const host = event.currentTarget;
        const stage = host.getBoundingClientRect();
        const bar = host.closest(".workspace-root")?.querySelector(".workspace-bar");
        const tools = host.parentElement?.querySelector(".atlas-cluster-row");
        const map = host.parentElement?.querySelector(".atlas-minimap");
        const { dx, dy } = focusPan({
          left: stage.left, right: stage.right,
          top: bar?.getBoundingClientRect().bottom ?? stage.top,
          bottom: tools?.getBoundingClientRect().top ?? stage.bottom,
        }, target.getBoundingClientRect(), control.getBoundingClientRect(), map?.getBoundingClientRect());
        if (Math.abs(dx) > 1 || Math.abs(dy) > 1) focus.onReveal(dx, dy);
      }}
      onBlur={() => focus.onKeyboardTask(null)}
      onPointerMoveCapture={() => focus.onKeyboardTask(null)}
      onPointerDown={compact ? undefined : interaction.onPointerDown}
      onPointerMove={compact ? undefined : interaction.onPointerMove}
      onPointerUp={compact ? undefined : (event) => interaction.onPointerUp(event, true)}
      onPointerCancel={compact ? undefined : (event) => interaction.onPointerUp(event, false)}
      onLostPointerCapture={compact ? undefined : event => {
        if (event.target === event.currentTarget) interaction.onPointerUp(event, false);
      }}
      style={
        compact
          ? undefined
          : { touchAction: "none", userSelect: "none", cursor: panning ? "grabbing" : "grab" }
      }
    >
      {empty}
      {compact ? (
        compactContent
      ) : empty ? null : (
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
              transform: `translate3d(${view.panX}px, ${view.panY}px, 0) scale(${view.scale})`,
              willChange: "transform",
              "--atlas-zoom": Math.round(view.scale * 10) / 10,
              "--tile-height": tileHeight,
            } as CSSProperties
          }
        >
          {overlays}
          {edges.length > 0 && <AtlasEdgeMarkers scale={view.scale} />}
          <AtlasEdgeLayer width={layout.width} height={layout.height} edges={edges} subgraph={focus.subgraph} />
          <AtlasCardLayer
            width={model.width}
            summaryOnly={summaryOnly}
            nodes={layout.nodes}
            positions={positions}
            selectedTaskId={focus.selectedTaskId}
            hoveredTaskId={focus.hoveredTaskId}
            draggingTaskId={interaction.draggingTaskId}
            filteredOutIds={filteredOutIds}
            workerByWorkerId={workerById}
            relationTaskIds={relationTaskIds}
            focusedTaskId={focus.hoveredTaskId ?? focus.selectedTaskId}
            density={density}
            cardMetrics={cardMetrics}
            tileSize={tileSize}
            zoomedId={focus.zoomedId} onFit={focus.onFit}
            onZoom={focus.onZoom}
            onHover={handleHover}
            onSelectTask={focus.onSelectTask}
          />
        </div>
      )}
      {children}
    </section>
  );
}
