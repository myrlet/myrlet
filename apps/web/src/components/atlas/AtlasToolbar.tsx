/**
 * Compact canvas pill: zoom readout, Fit, 1:1, Map, and the contextual
 * relationship/restore actions. The dependency-graph map opens above the pill;
 * the less-frequent layout tools live in one small overflow menu so the pill
 * stays a single quiet row.
 */

import { useEffect, useState } from "react";
import {
  GitFork,
  LayoutGrid,
  Map as MapIcon,
  Maximize2,
  Minimize2,
  MoreHorizontal,
  PanelRight,
  RotateCcw,
  Scan,
} from "lucide-react";

import { AtlasMinimap } from "./AtlasMinimap";
import type { AtlasLayout } from "../workAtlasLayout";
import type { AtlasFramingBounds, AtlasPosition } from "../workAtlasLayout";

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
}: AtlasToolbarProps) {
  const [mapOpen, setMapOpen] = useState(false);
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
    <div className="atlas-cluster atlas-cluster-left" role="toolbar" aria-label="Dependency graph controls">
      {mapOpen && bounds !== null ? (
        <AtlasMinimap
          nodes={nodes}
          positions={positions}
          bounds={bounds}
          nodeCount={nodes.length}
          viewWorld={viewWorld}
          onPanTo={onPanTo}
          onClose={() => setMapOpen(false)}
        />
      ) : null}

      <div className="atlas-cluster-row atlas-pill">
        <div className="atlas-zoom" aria-label="Zoom">
          <button
            type="button"
            className="atlas-zoom-btn"
            aria-label="Zoom out"
            title="Zoom out"
            onClick={zoomOut}
          >
            −
          </button>
          <span className="atlas-zoom-value tabular" title="Current zoom">
            {zoomPercent}%
          </span>
          <button
            type="button"
            className="atlas-zoom-btn"
            aria-label="Zoom in"
            title="Zoom in"
            onClick={zoomIn}
          >
            +
          </button>
        </div>
        <span className="atlas-floating-divider" aria-hidden="true" />
        <button
          type="button"
          className="atlas-pill-btn"
          aria-label="Fit view"
          aria-keyshortcuts="f"
          title="Fit view (F)"
          onClick={onFit}
        >
          <Scan size={14} strokeWidth={1.75} aria-hidden="true" />
          <span>Fit</span>
        </button>
        <button
          type="button"
          className="atlas-pill-btn"
          aria-label="Reset zoom to 100%"
          aria-keyshortcuts="0"
          title="Reset zoom (0)"
          onClick={resetZoom}
        >
          <span>1:1</span>
        </button>
        <button
          type="button"
          className="atlas-pill-btn"
          data-active={mapOpen ? "true" : undefined}
          aria-pressed={mapOpen}
          aria-label={mapOpen ? "Hide dependency graph map" : "Show dependency graph map"}
          title="Toggle minimap"
          onClick={() => setMapOpen((current) => !current)}
        >
          <MapIcon size={14} strokeWidth={1.75} aria-hidden="true" />
          <span>Map</span>
        </button>
        {restoreSnapshot ? (
          <button
            type="button"
            className="atlas-pill-btn"
            aria-label="Restore previous manual layout"
            title="Restore previous manual layout"
            onClick={onRestore}
          >
            <RotateCcw size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Restore</span>
          </button>
        ) : null}
        <details className="atlas-more-tools">
          <summary
            className="atlas-floating-btn atlas-more-trigger"
            data-icon-only="true"
            aria-label="More canvas tools"
            title="More canvas tools"
          >
            <MoreHorizontal size={14} strokeWidth={1.75} aria-hidden="true" />
          </summary>
          <div className="atlas-more-menu">
            {selectedTaskId !== null ? (
              <button
                type="button"
                className="atlas-more-item"
                data-active={inspectorOpen ? "true" : undefined}
                aria-pressed={inspectorOpen}
                aria-label="Task detail panel"
                aria-keyshortcuts="i"
                title="Toggle task detail (i)"
                onClick={onToggleInspector}
              >
                <PanelRight size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>Task detail</span>
              </button>
            ) : null}
            {selectedTaskId !== null || isolated ? (
              <button
                type="button"
                className="atlas-more-item"
                data-active={isolated ? "true" : undefined}
                aria-pressed={isolated}
                aria-label="Related nodes"
                title="Show only the current Task and its directly related nodes"
                onClick={onIsolateSelected}
              >
                <GitFork size={14} strokeWidth={1.75} aria-hidden="true" />
                <span>Related nodes</span>
              </button>
            ) : null}
            <button
              type="button"
              className="atlas-more-item"
              title="Reset manual card positions to auto layout"
              onClick={onArrange}
            >
              <LayoutGrid size={13} strokeWidth={1.75} aria-hidden="true" />
              <span>Rearrange</span>
            </button>
            <button
              type="button"
              className="atlas-more-item"
              title={fullscreen ? "Exit fullscreen" : "Enter fullscreen"}
              onClick={toggleFullscreen}
            >
              {fullscreen ? (
                <Minimize2 size={13} strokeWidth={1.75} aria-hidden="true" />
              ) : (
                <Maximize2 size={13} strokeWidth={1.75} aria-hidden="true" />
              )}
              <span>{fullscreen ? "Exit fullscreen" : "Fullscreen"}</span>
            </button>
          </div>
        </details>
      </div>
    </div>
  );
}
