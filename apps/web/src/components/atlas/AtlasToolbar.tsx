/** Floating canvas controls: overview map, zoom, fit, rearrange, fullscreen. */

import { useEffect, useState } from "react";
import {
  GitFork,
  LayoutGrid,
  Maximize2,
  Minimize2,
  RotateCcw,
  Scan,
} from "lucide-react";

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
}: AtlasToolbarProps) {
  const [fullscreen, setFullscreen] = useState(
    () => typeof document !== "undefined" && document.fullscreenElement !== null,
  );

  useEffect(() => {
    const onFullscreenChange = (): void => {
      setFullscreen(document.fullscreenElement !== null);
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);
    return () => document.removeEventListener("fullscreenchange", onFullscreenChange);
  }, []);

  const toggleFullscreen = (): void => {
    if (document.fullscreenElement !== null) {
      void document.exitFullscreen?.().catch(() => {});
    } else {
      void document.documentElement.requestFullscreen?.().catch(() => {});
    }
  };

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
            title="Zoom out (−)"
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
            title="Zoom in (+)"
            onClick={zoomIn}
          >
            +
          </button>
        </div>
        <span className="atlas-floating-divider" aria-hidden="true" />
        <button
          type="button"
          className="atlas-floating-btn"
          data-icon-only="true"
          aria-label="Fit view"
          title="Fit view (F)"
          onClick={onFit}
        >
          <Scan size={14} strokeWidth={1.75} aria-hidden="true" />
        </button>
        <button
          type="button"
          className="atlas-floating-btn"
          data-icon-only="true"
          aria-label="Rearrange"
          title="Reset manual card positions to auto layout"
          onClick={onArrange}
        >
          <LayoutGrid size={14} strokeWidth={1.75} aria-hidden="true" />
        </button>
        {selectedTaskId !== null || isolated ? (
          <button
            type="button"
            className="atlas-floating-btn"
            data-icon-only="true"
            data-active={isolated}
            aria-pressed={isolated}
            aria-label="Related nodes"
            title="Show only the current Task and its directly related nodes"
            onClick={onIsolateSelected}
          >
            <GitFork size={14} strokeWidth={1.75} aria-hidden="true" />
          </button>
        ) : null}
        {restoreSnapshot ? (
          <button
            type="button"
            className="atlas-floating-btn"
            data-icon-only="true"
            aria-label="Restore layout"
            title="Restore previous manual layout"
            onClick={onRestore}
          >
            <RotateCcw size={14} strokeWidth={1.75} aria-hidden="true" />
          </button>
        ) : null}
        <button
          type="button"
          className="atlas-floating-btn"
          data-icon-only="true"
          data-active={fullscreen || undefined}
          aria-pressed={fullscreen}
          aria-label={fullscreen ? "Exit fullscreen" : "Enter fullscreen"}
          title={fullscreen ? "Exit fullscreen" : "Enter fullscreen"}
          onClick={toggleFullscreen}
        >
          {fullscreen ? (
            <Minimize2 size={14} strokeWidth={1.75} aria-hidden="true" />
          ) : (
            <Maximize2 size={14} strokeWidth={1.75} aria-hidden="true" />
          )}
        </button>
      </div>
    </div>
  );
}
