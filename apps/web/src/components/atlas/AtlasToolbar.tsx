/** Floating canvas controls: overview map, zoom, fit, isolate, tools, legend. */

import { GitFork, LayoutGrid, Maximize2, RotateCcw } from "lucide-react";

import { AtlasMinimap } from "./AtlasMinimap";
import type { AtlasLayout } from "../workAtlasLayout";
import type { AtlasEdge, AtlasFramingBounds, AtlasPosition } from "../workAtlasLayout";

export interface AtlasToolbarProps {
  readonly nodes: AtlasLayout["nodes"];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly bounds: AtlasFramingBounds | null;
  readonly viewWorld: { x: number; y: number; width: number; height: number };
  readonly onPanTo: (point: AtlasPosition) => void;
  readonly zoomPercent: number;
  readonly zoomIn: () => void;
  readonly zoomOut: () => void;
  readonly resetZoom: () => void;
  readonly onFit: () => void;
  readonly isolated: boolean;
  readonly selectedTaskId: string | null;
  readonly onIsolateSelected: () => void;
  readonly inspectorOpen: boolean;
  readonly onToggleInspector: () => void;
  readonly restoreSnapshot: boolean;
  readonly onArrange: () => void;
  readonly onRestore: () => void;
  readonly edges: readonly AtlasEdge[];
}

export function AtlasToolbar({
  nodes,
  positions,
  bounds,
  viewWorld,
  onPanTo,
  zoomPercent,
  zoomIn,
  zoomOut,
  resetZoom,
  onFit,
  isolated,
  selectedTaskId,
  onIsolateSelected,
  restoreSnapshot,
  onArrange,
  onRestore,
  edges,
}: AtlasToolbarProps) {
  return (
    <div className="atlas-cluster atlas-cluster-left" role="toolbar" aria-label="Canvas controls">
      <AtlasMinimap
        nodes={nodes}
        positions={positions}
        bounds={bounds}
        nodeCount={nodes.length}
        viewWorld={viewWorld}
        onPanTo={onPanTo}
      />
      <div className="atlas-cluster-row">
        <div className="atlas-zoom" aria-label="Zoom">
          <button
            type="button"
            className="atlas-zoom-btn"
            aria-label="Zoom out"
            onClick={zoomOut}
          >
            −
          </button>
          <button
            type="button"
            className="atlas-zoom-value tabular"
            aria-label="Reset zoom to 100%"
            title="Click to reset zoom to 100% (0)"
            onClick={resetZoom}
          >
            {zoomPercent}%
          </button>
          <button
            type="button"
            className="atlas-zoom-btn"
            aria-label="Zoom in"
            onClick={zoomIn}
          >
            +
          </button>
        </div>
        <button
          type="button"
          className="atlas-floating-btn"
          aria-label="Fit canvas"
          title="Fit canvas (F)"
          onClick={onFit}
        >
          <Maximize2 size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>Fit</span>
        </button>
        {selectedTaskId !== null || isolated ? (
          <button
            type="button"
            className="atlas-floating-btn"
            data-active={isolated}
            aria-pressed={isolated}
            aria-label="Related nodes"
            title="Show only the current Task and its directly related nodes"
            onClick={onIsolateSelected}
          >
            <GitFork size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>Related nodes</span>
          </button>
        ) : null}
        <button
          type="button"
          className="atlas-floating-btn"
          aria-label="Rearrange"
          title="Reset manual card positions to auto layout"
          onClick={onArrange}
        >
          <LayoutGrid size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>Rearrange</span>
        </button>
        {restoreSnapshot ? (
          <button
            type="button"
            className="atlas-floating-btn"
            aria-label="Restore layout"
            title="Restore previous manual layout"
            onClick={onRestore}
          >
            <RotateCcw size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>Restore</span>
          </button>
        ) : null}
        {edges.length === 0 ? null : (
          <ul
            className="atlas-legend atlas-legend-floating"
            aria-label="Relationship line styles"
          >
            <li className="atlas-legend-item">
              <span className="atlas-legend-line" data-kind="parent" aria-hidden="true" />
              <span>Parent</span>
            </li>
            <li className="atlas-legend-item">
              <span
                className="atlas-legend-line"
                data-kind="dependency"
                aria-hidden="true"
              />
              <span>Dep</span>
            </li>
          </ul>
        )}
      </div>
    </div>
  );
}
