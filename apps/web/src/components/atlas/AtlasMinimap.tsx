/**
 * Board overview minimap.
 *
 * A fold-away map of the deterministic layout with the current viewport
 * rectangle. Clicking anywhere in the body pans the stage to that world point.
 * Phones start folded because the first frame shows a single root card.
 */

import { useEffect, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { ChevronDown, ChevronUp } from "lucide-react";

import { MINIMAP_HEIGHT, MINIMAP_WIDTH, minimapScaleFor, worldPointFromMinimap } from "./atlasViewport";
import { NODE_WIDTH, nodeHeightFor } from "../workAtlasLayout";
import type { AtlasFramingBounds, AtlasLayout, AtlasPosition } from "../workAtlasLayout";

/** Small or phone layouts start folded: the map should not crowd a simple graph. */
const startsOpen = (nodeCount: number): boolean =>
  nodeCount > 8 &&
  (typeof window === "undefined" ||
    typeof window.matchMedia !== "function" ||
    !window.matchMedia("(max-width: 720px)").matches);

interface AtlasMinimapProps {
  readonly nodes: AtlasLayout["nodes"];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly bounds: AtlasFramingBounds | null;
  readonly nodeCount: number;
  readonly viewWorld: { x: number; y: number; width: number; height: number };
  readonly onPanTo: (point: AtlasPosition) => void;
}

export function AtlasMinimap({ nodes, positions, bounds, nodeCount, viewWorld, onPanTo }: AtlasMinimapProps) {
  const [open, setOpen] = useState(() => startsOpen(nodeCount));

  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
      return;
    }
    const media = window.matchMedia("(max-width: 720px)");
    const onChange = (): void => {
      if (media.matches) {
        setOpen(false);
      }
    };
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, []);

  if (bounds === null) return null;
  const minimapScale = minimapScaleFor(bounds);
  /* Clamped to the map: a stage wider than the framed set would otherwise draw
     a viewport rectangle larger than the map and hide every card under it. */
  const viewLeft = Math.max(0, Math.min(MINIMAP_WIDTH, (viewWorld.x - bounds.minX) * minimapScale));
  const viewTop = Math.max(0, Math.min(MINIMAP_HEIGHT, (viewWorld.y - bounds.minY) * minimapScale));
  const viewRight = Math.max(
    viewLeft,
    Math.min(MINIMAP_WIDTH, (viewWorld.x + viewWorld.width - bounds.minX) * minimapScale),
  );
  const viewBottom = Math.max(
    viewTop,
    Math.min(MINIMAP_HEIGHT, (viewWorld.y + viewWorld.height - bounds.minY) * minimapScale),
  );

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
    <div className="atlas-minimap" data-collapsed={!open}>
      <div className="atlas-minimap-head">
        <span className="atlas-minimap-title">OVERVIEW</span>
        <button
          type="button" className="atlas-minimap-collapse" aria-expanded={open}
          aria-label={open ? "Collapse minimap" : "Expand minimap"}
          title={open ? "Collapse minimap" : "Expand minimap"}
          onClick={() => setOpen((current) => !current)}
        >
          {open ? <ChevronDown size={12} aria-hidden="true" /> : <ChevronUp size={12} aria-hidden="true" />}
        </button>
      </div>
      {open ? (
        <button
          type="button" className="atlas-minimap-body"
          aria-label="Minimap overview — click to pan the canvas"
          onClick={handleClick}
          style={{ position: "relative", width: MINIMAP_WIDTH, height: MINIMAP_HEIGHT, padding: 0 }}
        >
          {nodes.map((node) => {
            const position = positions.get(node.task.id);
            if (!position) return null;
            return (
              <span
                key={node.task.id} className="atlas-minimap-node" data-tone={node.task.status} aria-hidden="true"
                style={{
                  position: "absolute",
                  left: (position.x - bounds.minX) * minimapScale,
                  top: (position.y - bounds.minY) * minimapScale,
                  width: Math.max(2, NODE_WIDTH * minimapScale),
                  height: Math.max(2, nodeHeightFor(node.task.status) * minimapScale),
                }}
              />
            );
          })}
          <span
            className="atlas-minimap-viewport" aria-hidden="true"
            style={{
              position: "absolute",
              left: viewLeft,
              top: viewTop,
              width: Math.max(2, viewRight - viewLeft),
              height: Math.max(2, viewBottom - viewTop),
            }}
          />
        </button>
      ) : null}
    </div>
  );
}
