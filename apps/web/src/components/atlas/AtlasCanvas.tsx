/**
 * Board stage: the transformed world layer, its relationship edges, and Task
 * cards, plus whatever overlays the board places on top.
 *
 * Pure rendering around one pan/zoom transform plus the pointer handlers that
 * turn presses into canvas pan and card drags. All data arrives derived, grouped
 * by the concern it belongs to.
 */

import { useLayoutEffect, useState } from "react";
import type { CSSProperties, PointerEvent as ReactPointerEvent, ReactNode, RefObject } from "react";

import { AtlasCardLayer } from "./AtlasCardLayer";
import { AtlasEdgeLayer } from "./AtlasEdges";
import type { AtlasCardMetrics } from "./atlasProjection";
import { SUMMARY_THRESHOLD, type AtlasDensity } from "./atlasViewport";
import { NODE_HEIGHT } from "../workAtlasLayout";
import type { AtlasEdge, AtlasLayout, AtlasPosition, AtlasSubgraph, AtlasView } from "../workAtlasLayout";
import type { WorkerRecord } from "../../api/types";

/** What the camera currently shows. */
interface AtlasFrame {
  readonly view: AtlasView;
  readonly panning: boolean;
  readonly animating?: boolean;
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
  const { view, panning, animating = false } = frame;
  const compact = compactContent !== undefined;
  const summaryOnly = view.scale < SUMMARY_THRESHOLD;
  // Restoring focus after a modal should restore emphasis without replaying
  // the trail. Only a fresh pointer or keyboard inspection starts a new walk.
  const [traceEnabled, setTraceEnabled] = useState(true);
  useLayoutEffect(() => {
    if (focus.overlayOpen) setTraceEnabled(false);
  }, [focus.overlayOpen]);
  const { layout, positions, edges, workerById, density, cardMetrics, filteredOutIds, relationTaskIds, selectedTaskId } = model;
  const tileHeight = (cardMetrics?.standardHeight ?? NODE_HEIGHT) * view.scale;
  const tileSize = density !== "expanded" ? undefined : tileHeight >= 300 ? "large" : cardMetrics ? "medium" : undefined;
  return (
    <section
      ref={stageRef}
      tabIndex={-1}
      className={compact ? "atlas-stage atlas-stage-compact" : "atlas-stage"}
      aria-label={compact ? "Task relationships" : "Dependency graph canvas"}
      data-panning={compact ? undefined : panning}
      data-tiled={!!cardMetrics || undefined}
      data-low-zoom={summaryOnly || undefined}
      data-dense={view.scale < 0.62 || undefined}
      onFocus={compact ? undefined : event => {
        const control = event.target;
        if (!control.matches(":focus-visible") || !event.currentTarget.contains(control)) return;
        const card = control.closest<HTMLElement>(".atlas-node");
        const target = card ?? control.closest<HTMLElement>(".atlas-group-toggle");
        if (!target) return;
        focus.onKeyboardTask(card?.dataset.taskId ?? null);
        const stage = event.currentTarget.getBoundingClientRect();
        const bounds = target.getBoundingClientRect();
        const rect = bounds.height + 16 > stage.height ? control.getBoundingClientRect() : bounds;
        const computed = getComputedStyle(event.currentTarget);
        const topInset = (parseFloat(computed.getPropertyValue("--dock-clear")) || 48) + 20;
        const bottomInset = (parseFloat(computed.getPropertyValue("--dock-foot")) || 68) + 12;
        const dx = Math.max(0, stage.left + 8 - rect.left) - Math.max(0, rect.right - stage.right + 8);
        const dy = Math.max(0, stage.top + topInset - rect.top) - Math.max(0, rect.bottom - stage.bottom + bottomInset);
        if (Math.abs(dx) > 1 || Math.abs(dy) > 1) focus.onReveal(dx, dy);
      }}
      onBlur={() => focus.onKeyboardTask(null)}
      onPointerMoveCapture={event => {
        if (event.pointerType !== "touch") setTraceEnabled(true);
        focus.onKeyboardTask(null);
      }}
      onKeyDownCapture={event => {
        if (event.key === "Tab") setTraceEnabled(true);
      }}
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
              transform: `translate(${view.panX}px, ${view.panY}px) scale(${view.scale})`,
              "--atlas-zoom": view.scale,
              "--tile-height": tileHeight,
            } as CSSProperties
          }
        >
          {overlays}
          <AtlasEdgeLayer width={layout.width} height={layout.height} edges={edges} subgraph={focus.subgraph}
            traceFrom={!traceEnabled || focus.overlayOpen || summaryOnly || panning || interaction.draggingTaskId
              ? null : focus.hoveredTaskId ?? selectedTaskId} />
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
            tileSize={tileSize}
            zoomedId={focus.zoomedId} onFit={focus.onFit}
            onZoom={focus.onZoom}
            onHover={focus.onHover}
            onSelectTask={focus.onSelectTask}
          />
        </div>
      )}
      {children}
    </section>
  );
}
