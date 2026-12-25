/**
 * Dependency Graph map.
 *
 * A compact map of the deterministic layout with the current viewport
 * rectangle. The Map control in the bottom-left toolbar toggles it above the
 * toolbar; clicking anywhere in the body pans the stage to that world point.
 */

import { useRef, type MouseEvent, type PointerEvent } from "react";
import { ChevronDown } from "lucide-react";

import {
  MINIMAP_HEIGHT,
  MINIMAP_WIDTH,
  minimapPointFor,
  minimapRectFor,
  minimapScaleFor,
  worldPointFromMinimap,
} from "./atlasViewport";
import { taskStateMeta } from "../../format";
import { NODE_WIDTH, nodeHeightFor } from "../workAtlasLayout";
import type { AtlasFramingBounds, AtlasLayout, AtlasPosition } from "../workAtlasLayout";
import { cardWidthFor, projectedCardHeight, type AtlasCardMetrics } from "./atlasProjection";

interface AtlasMinimapProps {
  readonly tiles?: AtlasCardMetrics;
  readonly nodes: AtlasLayout["nodes"];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly bounds: AtlasFramingBounds | null;
  readonly nodeCount: number;
  readonly viewWorld: { x: number; y: number; width: number; height: number };
  readonly onPanTo: (point: AtlasPosition) => void;
  /** Hides the map; the toolbar's Map control owns the open state. */
  readonly onClose: () => void;
}

export function AtlasMinimap({
  tiles,
  nodes,
  positions,
  bounds,
  nodeCount,
  viewWorld,
  onPanTo,
  onClose,
}: AtlasMinimapProps) {
  const drag = useRef<{ id: number; x: number; y: number; moved: boolean } | null>(null);
  if (bounds === null) return null;
  const widthFor = (id: string) => tiles ? cardWidthFor(tiles, id) : NODE_WIDTH;
  const minimapScale = minimapScaleFor(bounds);
  const viewport = minimapRectFor(bounds, minimapScale, viewWorld);

  const pan = (point: AtlasPosition) => {
    onPanTo({
      x: Math.max(bounds.minX, Math.min(bounds.minX + bounds.width, point.x)),
      y: Math.max(bounds.minY, Math.min(bounds.minY + bounds.height, point.y)),
    });
  };
  const localPoint = (event: MouseEvent<HTMLButtonElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    return worldPointFromMinimap(bounds, minimapScale, event.clientX - rect.left, event.clientY - rect.top);
  };
  const selectPoint = (event: MouseEvent<HTMLButtonElement>) => {
    const point = localPoint(event);
    // A one-pixel pointer rounding error on the map spans many world units.
    // Center an explicitly clicked card, while drags follow the pointer.
    for (const node of nodes) {
      const position = positions.get(node.task.id);
      if (!position) continue;
      const width = widthFor(node.task.id);
      const height = tiles ? projectedCardHeight(node.task.status, tiles) : nodeHeightFor(node.task.status);
      const x = point.x - position.x;
      const y = point.y - position.y;
      if (x >= 0 && x <= width && y >= 0 && y <= height) {
        pan({ x: position.x + width / 2, y: position.y + height / 2 });
        return;
      }
    }
    pan(point);
  };
  const move = (event: PointerEvent<HTMLButtonElement>) => {
    const start = drag.current;
    if (!start || start.id !== event.pointerId) return;
    const dx = event.clientX - start.x;
    const dy = event.clientY - start.y;
    if (!start.moved && Math.hypot(dx, dy) < 3) return;
    start.moved = true;
    pan(localPoint(event));
  };
  const center = () => pan({ x: bounds.minX + bounds.width / 2, y: bounds.minY + bounds.height / 2 });

  return (
    <div className="atlas-minimap">
      <div className="atlas-minimap-head">
        <span className="atlas-minimap-title">Overview</span>
        <span className="atlas-minimap-count tabular">
          {nodeCount} {nodeCount === 1 ? "node" : "nodes"}
        </span>
        <button
          type="button"
          className="atlas-minimap-collapse"
          aria-label="Hide dependency graph map"
          title="Hide map"
          onClick={onClose}
        >
          <ChevronDown size={12} aria-hidden="true" />
        </button>
      </div>
      <button
        type="button"
        className="atlas-minimap-body"
        aria-label="Dependency graph map"
        aria-description="Click or drag to pan. Use arrow keys to move and Enter to center."
        onClick={event => {
          if (!event.detail) center();
          else if (!drag.current?.moved) selectPoint(event);
          drag.current = null;
        }}
        onPointerDown={event => {
          if (event.button !== 0 || !event.isPrimary) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          drag.current = { id: event.pointerId, x: event.clientX, y: event.clientY, moved: false };
        }}
        onPointerMove={event => { if (event.buttons & 1) move(event); }}
        onPointerUp={move}
        onPointerCancel={() => { drag.current = null; }}
        onKeyDown={event => {
          if (event.altKey || event.metaKey || event.ctrlKey || event.nativeEvent.isComposing) return;
          const step = event.shiftKey ? .5 : .15;
          const delta = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[event.key];
          if (!delta) return;
          event.preventDefault();
          pan({
            x: viewWorld.x + viewWorld.width * (.5 + delta[0] * step),
            y: viewWorld.y + viewWorld.height * (.5 + delta[1] * step),
          });
        }}
        style={{ position: "relative", width: MINIMAP_WIDTH, height: MINIMAP_HEIGHT, padding: 0 }}
      >
        {nodes.map((node) => {
          const position = positions.get(node.task.id);
          if (!position) return null;
          const point = minimapPointFor(bounds, minimapScale, position);
          return (
            <span
              key={node.task.id}
              className="atlas-minimap-node"
              data-tone={taskStateMeta(node.task.status).tone}
              aria-hidden="true"
              style={{
                position: "absolute",
                left: point.x,
                top: point.y,
                width: Math.max(2, widthFor(node.task.id) * minimapScale),
                height: Math.max(2, (tiles ? projectedCardHeight(node.task.status, tiles) : nodeHeightFor(node.task.status)) * minimapScale),
              }}
            />
          );
        })}
        <span
          className="atlas-minimap-viewport"
          aria-hidden="true"
          style={{
            position: "absolute",
            left: viewport.left,
            top: viewport.top,
            width: viewport.width,
            height: viewport.height,
          }}
        />
      </button>
    </div>
  );
}
