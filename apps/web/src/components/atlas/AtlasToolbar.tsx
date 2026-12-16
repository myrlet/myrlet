/** Fit and the current zoom stay visible. Other canvas tools share the zoom menu. */
import { useEffect, useRef, useState } from "react";
import {
  GitFork,
  LayoutGrid,
  Map as MapIcon,
  Maximize2,
  Minimize2,
  ChevronDown,
  Minus,
  Plus,
  Check,
  RotateCcw,
  Scan,
} from "lucide-react";

import { DropdownMenu, MenuCheckbox, MenuItem } from "../../shared/ui/DropdownMenu";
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
  restoreSnapshot,
  onArrange,
  onRestore,
}: AtlasToolbarProps) {
  const [mapOpen, setMapOpen] = useState(false);
  const zoomTrigger = useRef<HTMLButtonElement>(null);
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
          onClose={() => {
            setMapOpen(false);
            zoomTrigger.current?.focus({ preventScroll: true });
          }}
        />
      ) : null}

      <div className="atlas-cluster-row atlas-pill">
        <button
          type="button"
          className="atlas-pill-btn"
          aria-label="Fit view"
          aria-keyshortcuts="f"
          title="Fit view (F)"
          onClick={onFit}
        >
          <Scan size={14} strokeWidth={1.75} aria-hidden />
          Fit
        </button>
        <span className="atlas-floating-divider" aria-hidden />
        <DropdownMenu
          label="Canvas tools"
          align="start"
          className="min-w-[176px]"
          trigger={
            <button ref={zoomTrigger} type="button" className="atlas-pill-btn tabular" aria-label={`Zoom ${zoomPercent}%`}>
              {zoomPercent}% <ChevronDown size={12} aria-hidden />
            </button>
          }
        >
          <MenuItem className="atlas-more-item" closeOnClick={false} onClick={zoomIn}>
            <Plus size={14} />
            Zoom in
          </MenuItem>
          <MenuItem className="atlas-more-item" closeOnClick={false} onClick={zoomOut}>
            <Minus size={14} />
            Zoom out
          </MenuItem>
          <MenuItem className="atlas-more-item" onClick={resetZoom}>
            <Scan size={14} />
            1:1
          </MenuItem>
          <MenuCheckbox className="atlas-more-item" checked={mapOpen} onCheckedChange={setMapOpen} closeOnClick>
            <MapIcon size={14} />
            Minimap {mapOpen && <Check size={13} className="ml-auto" />}
          </MenuCheckbox>
          {restoreSnapshot && (
            <MenuItem className="atlas-more-item" onClick={onRestore}>
              <RotateCcw size={14} />
              Restore
            </MenuItem>
          )}
          {selectedTaskId !== null || isolated ? (
            <MenuItem
              className="atlas-more-item"
              data-active={isolated ? "true" : undefined}
              aria-pressed={isolated}
              aria-label="Related nodes"
              title="Show only the current Task and its directly related nodes"
              onClick={onIsolateSelected}
            >
              <GitFork size={14} strokeWidth={1.75} aria-hidden="true" />
              <span>Related nodes</span>
            </MenuItem>
          ) : null}
          <MenuItem
            className="atlas-more-item"
            title="Reset manual card positions to auto layout"
            onClick={onArrange}
          >
            <LayoutGrid size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>Rearrange</span>
          </MenuItem>
          <MenuItem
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
          </MenuItem>
        </DropdownMenu>
      </div>
    </div>
  );
}
