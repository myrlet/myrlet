/**
 * Dependency Graph map.
 *
 * A compact map of the deterministic layout with the current viewport
 * rectangle. The Map control in the bottom-left toolbar toggles it above the
 * toolbar; clicking anywhere in the body pans the stage to that world point.
 */

import { memo, useMemo, useRef, useState, type MouseEvent, type PointerEvent } from "react";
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
  readonly filteredOutIds: ReadonlySet<string> | null;
  readonly selected: string | null;
  readonly onLocate: (id: string) => void;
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
  tiles, selected, onLocate, filteredOutIds,
  nodes,
  positions,
  bounds,
  nodeCount,
  viewWorld,
  onPanTo,
  onClose,
}: AtlasMinimapProps) {
  const [query, setQuery] = useState("");
  const drag = useRef<{
    id: number; x: number; y: number; moved: boolean;
    origin: AtlasPosition; scale: number; inside: boolean;
  } | null>(null);
  // Typing or a changed task set affects search; camera ticks do not.
  const term = query.trim().toLowerCase();
  const eligible = useMemo(() => filteredOutIds ? nodes.filter(node => !filteredOutIds.has(node.task.id)) : nodes,
    [filteredOutIds, nodes]);
  const matches = useMemo(() => term ? eligible.filter(({ task }) =>
    `${task.title} ${task.id} @${task.handle ?? ""}`.toLowerCase().includes(term)) : [], [eligible, term]);
  if (bounds === null) return null;
  const widthFor = (id: string) => tiles ? cardWidthFor(tiles, id) : NODE_WIDTH;
  const minimapScale = minimapScaleFor(bounds);
  const viewport = minimapRectFor(bounds, minimapScale, viewWorld);

  function locateNext() {
    if (!matches.length) return;
    const index = matches.findIndex(node => node.task.id === selected);
    onLocate(matches[(index + 1) % matches.length].task.id);
  }
  const pan = (point: AtlasPosition) => {
    onPanTo({
      x: Math.max(bounds.minX, Math.min(bounds.minX + bounds.width, point.x)),
      y: Math.max(bounds.minY, Math.min(bounds.minY + bounds.height, point.y)),
    });
  };
  const selectPoint = (event: MouseEvent<HTMLButtonElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    const point = worldPointFromMinimap(bounds, minimapScale, event.clientX - rect.left, event.clientY - rect.top);
    // A one-pixel pointer rounding error on the map spans many world units.
    // Center an explicitly clicked card, while drags follow the pointer.
    for (const node of eligible) {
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
    // A clipped viewport can have its center outside the board. Only the
    // stage's visibility clamp applies to that grab, just like a canvas pan.
    const target = { x: start.origin.x + dx / start.scale, y: start.origin.y + dy / start.scale };
    if (start.inside) onPanTo(target);
    else pan(target);
  };
  const center = () => pan({ x: bounds.minX + bounds.width / 2, y: bounds.minY + bounds.height / 2 });

  return (
    <div className="atlas-minimap">
      <div className="atlas-minimap-head">
        <span className="atlas-minimap-title">Overview</span>
        <span className="atlas-minimap-count tabular">
          {filteredOutIds && `${eligible.length} / `}{nodeCount} {nodeCount === 1 ? "node" : "nodes"}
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
      {nodeCount >= 120 && <div className="map-find">
        <input className="input" type="search" aria-label="Locate mapped task" placeholder="Title, ID or @handle"
          value={query} onChange={event => setQuery(event.target.value)} onKeyDown={event => {
            if (event.key !== "Enter" || !matches.length || event.nativeEvent.isComposing) return;
            event.preventDefault();
            locateNext();
          }} />
        {term && <button type="button" disabled={!matches.length} onClick={locateNext}>{matches.length ? `Locate next · ${matches.length}` : "No matches"}</button>}
      </div>}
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
          const rect = event.currentTarget.getBoundingClientRect();
          const x = event.clientX - rect.left, y = event.clientY - rect.top;
          const inside = x >= viewport.left && y >= viewport.top &&
            x <= viewport.left + viewport.width && y <= viewport.top + viewport.height;
          const origin = inside
            ? { x: viewWorld.x + viewWorld.width / 2, y: viewWorld.y + viewWorld.height / 2 }
            : worldPointFromMinimap(bounds, minimapScale, x, y);
          drag.current = { id: event.pointerId, x: event.clientX, y: event.clientY, moved: false,
            origin, scale: minimapScale, inside };
        }}
        onPointerMove={event => { if (event.buttons & 1) move(event); }}
        onPointerUp={move}
        onPointerCancel={event => { if (event.pointerId === drag.current?.id) drag.current = null; }}
        onKeyDown={event => {
          if (event.altKey || event.metaKey || event.ctrlKey || event.nativeEvent.isComposing) return;
          const step = event.shiftKey ? .5 : .15;
          const delta = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[event.key];
          if (!delta) return;
          event.preventDefault();
          onPanTo({
            x: viewWorld.x + viewWorld.width * (.5 + delta[0] * step),
            y: viewWorld.y + viewWorld.height * (.5 + delta[1] * step),
          });
        }}
        style={{ position: "relative", width: MINIMAP_WIDTH, height: MINIMAP_HEIGHT, padding: 0 }}
      >
        <MapMarkers filteredOutIds={filteredOutIds} nodes={nodes} positions={positions} bounds={bounds}
          minimapScale={minimapScale} tiles={tiles} selected={selected} />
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

// Panning only moves the viewport rectangle, not hundreds of node markers.
const MapMarkers = memo(function MapMarkers({ nodes, positions, bounds, minimapScale, tiles, selected, filteredOutIds }:
  Pick<AtlasMinimapProps, "nodes" | "positions" | "tiles" | "selected" | "filteredOutIds"> &
    { bounds: AtlasFramingBounds; minimapScale: number }) {
  const origin = minimapPointFor(bounds, minimapScale, { x: 0, y: 0 });
  return nodes.map((node) => {
    const position = positions.get(node.task.id);
    if (!position) return null;
    return (
      <span
        key={node.task.id}
        className="atlas-minimap-node"
        data-filtered={filteredOutIds?.has(node.task.id) || undefined}
        data-current={node.task.id === selected || undefined}
        data-tone={taskStateMeta(node.task.status).tone}
        aria-hidden="true"
        style={{
          position: "absolute",
          left: origin.x + position.x * minimapScale,
          top: origin.y + position.y * minimapScale,
          width: Math.max(2, (tiles ? cardWidthFor(tiles, node.task.id) : NODE_WIDTH) * minimapScale),
          height: Math.max(2, (tiles ? projectedCardHeight(node.task.status, tiles) : nodeHeightFor(node.task.status)) * minimapScale),
        }}
      />
    );
  });
});
