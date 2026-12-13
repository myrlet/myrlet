/**
 * Dependency Graph map.
 *
 * A compact map of the deterministic layout with the current viewport
 * rectangle. The Map control in the bottom-left toolbar toggles it above the
 * toolbar; clicking anywhere in the body pans the stage to that world point.
 */

import type { MouseEvent as ReactMouseEvent } from "react";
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

interface AtlasMinimapProps {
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
  nodes,
  positions,
  bounds,
  nodeCount,
  viewWorld,
  onPanTo,
  onClose,
}: AtlasMinimapProps) {
  if (bounds === null) return null;
  const minimapScale = minimapScaleFor(bounds);
  const viewport = minimapRectFor(bounds, minimapScale, viewWorld);

  const handleClick = (event: ReactMouseEvent<HTMLButtonElement>): void => {
    const rect = event.currentTarget.getBoundingClientRect();
    onPanTo(
      worldPointFromMinimap(
        bounds,
        minimapScale,
        event.clientX - rect.left,
        event.clientY - rect.top,
      ),
    );
  };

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
        aria-label="Dependency graph map — click to pan the canvas"
        onClick={handleClick}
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
              data-tone={taskStateMeta(node.task).tone}
              aria-hidden="true"
              style={{
                position: "absolute",
                left: point.x,
                top: point.y,
                width: Math.max(2, NODE_WIDTH * minimapScale),
                height: Math.max(2, nodeHeightFor(node.task) * minimapScale),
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
