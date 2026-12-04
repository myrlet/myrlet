/** Floating canvas controls: overview map, zoom, fit, isolate, tools, legend. */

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
  inspectorOpen,
  onToggleInspector,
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
        <button type="button" className="atlas-floating-btn" title="Fit canvas (F)" onClick={onFit}>
          Fit
        </button>
        <button
          type="button"
          className="atlas-floating-btn"
          data-active={isolated}
          aria-pressed={isolated}
          disabled={selectedTaskId === null}
          title="仅显示当前任务及其直接关联节点"
          onClick={onIsolateSelected}
        >
          关联节点
        </button>
        <button
          type="button"
          className="atlas-floating-btn"
          data-active={inspectorOpen}
          aria-pressed={inspectorOpen}
          title="Toggle Inspector (I)"
          onClick={onToggleInspector}
        >
          Inspector
        </button>
        <details className="atlas-more-tools">
          <summary className="atlas-floating-btn atlas-more-trigger">更多</summary>
          <div className="atlas-more-menu">
            <button type="button" className="atlas-more-item" onClick={onArrange}>
              重新排列
            </button>
            {restoreSnapshot ? (
              <button type="button" className="atlas-more-item" onClick={onRestore}>
                恢复自动布局
              </button>
            ) : null}
          </div>
        </details>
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
