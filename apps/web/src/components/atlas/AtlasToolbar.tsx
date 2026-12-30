import { memo, useEffect, useRef, useState, type Ref } from "react";
import { Ellipsis, GitFork, Grid2X2, List, ListRestart, Map as MapIcon, Maximize2, Minimize2, Minus, Plus, Scan, type LucideIcon } from "lucide-react";
import { Tooltip } from "../../shared/ui/Tooltip";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { MAX_SCALE, extendsBeyondView, minimumZoom } from "./atlasViewport";
import { AtlasMinimap } from "./AtlasMinimap";
import type { AtlasLayout } from "../workAtlasLayout";
import type { AtlasFramingBounds, AtlasPosition } from "../workAtlasLayout";
import type { AtlasCardMetrics } from "./atlasProjection";

export interface AtlasToolbarProps {
  readonly compact: boolean;
  readonly showListLabel: boolean;
  readonly onToggleList: () => void;
  readonly tiles?: AtlasCardMetrics;
  readonly onToggleTiles: () => void;
  readonly filteredOutIds: ReadonlySet<string> | null;
  readonly nodes: AtlasLayout["nodes"];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly bounds: AtlasFramingBounds | null;
  readonly viewWorld: { x: number; y: number; width: number; height: number };
  readonly onLocate: (id: string) => void;
  readonly onPanTo: (point: AtlasPosition) => void;
  readonly scale: number;
  readonly zoomIn: () => void;
  readonly zoomOut: () => void;
  readonly resetZoom: () => void;
  readonly onFit: () => void;
  readonly isolated: boolean;
  readonly selectedTaskId: string | null;
  readonly onIsolateSelected: () => void;
  readonly hasManualPositions: boolean;
  readonly onArrange: () => void;
}

// The map rectangle follows every pan. Unchanged controls and their tooltips need not.
const Tool = memo(function Tool({ label, hint = label, glyph: Glyph, pressed, unavailable, onClick, shortcut, ref }: {
  label: string;
  hint?: string;
  glyph: LucideIcon;
  pressed?: boolean;
  unavailable?: boolean;
  onClick: () => void;
  shortcut?: string;
  ref?: Ref<HTMLButtonElement>;
}) {
  const title = shortcut ? `${hint} (${shortcut})` : hint;
  return (
    <Tooltip label={title}>
      <button ref={ref} type="button" title={title} className="atlas-pill-btn" aria-label={label} aria-keyshortcuts={shortcut}
        aria-pressed={pressed} aria-disabled={unavailable || undefined} onClick={unavailable ? undefined : onClick}>
        <Glyph size={16} strokeWidth={1.75} aria-hidden />
      </button>
    </Tooltip>
  );
});

export function AtlasToolbar({
  compact, showListLabel, onToggleList,
  nodes,
  filteredOutIds,
  tiles,
  onToggleTiles,
  positions,
  bounds,
  viewWorld,
  onPanTo,
  onLocate,
  scale,
  zoomIn,
  zoomOut,
  resetZoom,
  onFit,
  isolated,
  selectedTaskId,
  onIsolateSelected,
  hasManualPositions,
  onArrange,
}: AtlasToolbarProps) {
  const [more, setMore] = useState(false);
  const [mapChoice, setMapChoice] = useState<boolean>();
  const overflows = !!bounds && extendsBeyondView(bounds, viewWorld);
  const autoMap = viewWorld.width * scale >= 1024 && viewWorld.height * scale >= 560 &&
    !!bounds && (bounds.width > viewWorld.width || bounds.height > viewWorld.height);
  const mapOpen = !compact && overflows && (mapChoice ?? autoMap);
  const mapTrigger = useRef<HTMLButtonElement>(null);
  const moreTrigger = useRef<HTMLButtonElement>(null);
  const moreTools = useRef<HTMLDivElement>(null);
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
  useEffect(() => {
    if (!more) return;
    const dismiss = (event: PointerEvent) => {
      const target = event.target;
      if (target instanceof Node && (moreTools.current?.contains(target) || moreTrigger.current?.contains(target))) return;
      setMore(false);
    };
    const dismissKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      event.preventDefault();
      setMore(false);
      moreTrigger.current?.focus({ preventScroll: true });
    };
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("keydown", dismissKey);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("keydown", dismissKey);
    };
  }, [more]);

  const toggleFullscreen = (): void => {
    if (document.fullscreenElement !== null) {
      void document.exitFullscreen?.().catch(() => {});
    } else {
      void document.documentElement.requestFullscreen?.().catch(() => {});
    }
  };

  const zoomPercent = Math.round(scale * 100) || "<1";
  const fullscreenLabel = fullscreen ? "Exit fullscreen" : "Enter fullscreen";
  function closeMap() {
    setMapChoice(false);
    mapTrigger.current?.focus({ preventScroll: true });
  }
  function closeMore() {
    setMore(false);
    moreTrigger.current?.focus({ preventScroll: true });
  }
  return (
    <div className="atlas-cluster atlas-cluster-left" onKeyDown={event => {
      if (event.key !== "Escape" || !isPlainKey(event)) return;
      if (more) {
        event.preventDefault();
        closeMore();
        return;
      }
      if (!mapOpen) return;
      event.preventDefault();
      closeMap();
    }}>
      <div className="atlas-cluster-row atlas-pill" role="toolbar" aria-label="Dependency graph controls"
        onKeyDown={event => {
          if (!isPlainKey(event)) return;
          const buttons = Array.from(event.currentTarget.querySelectorAll("button"));
          const index = buttons.indexOf(event.target as HTMLButtonElement);
          const next = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: buttons.length - 1 }[event.key];
          if (next === undefined || index < 0) return;
          event.preventDefault();
          buttons[(next + buttons.length) % buttons.length].focus({ preventScroll: true });
        }}>
        {!compact && <>
          <Tool label="Zoom out" glyph={Minus} onClick={zoomOut} unavailable={scale <= minimumZoom(scale)} />
          <Tooltip label="Reset to 100% (0)">
            <button type="button" title="Reset zoom to 100% (0)" className="atlas-pill-btn atlas-scale tabular" aria-keyshortcuts="0"
              aria-label={`Zoom ${zoomPercent}%, reset to 100%`} onClick={resetZoom}>{zoomPercent}%</button>
          </Tooltip>
          <Tool label="Zoom in" glyph={Plus} onClick={zoomIn} unavailable={scale >= MAX_SCALE} />
          <span className="atlas-floating-divider" aria-hidden />
          <Tool label="Fit view" glyph={Scan} shortcut="f" onClick={onFit} />
          <Tool ref={mapTrigger} label="Minimap" glyph={MapIcon} pressed={mapOpen} unavailable={!overflows}
            hint={mapOpen ? "Hide minimap" : "Show minimap"}
            onClick={() => { if (!mapOpen) setMore(false); setMapChoice(!mapOpen); }} />
        </>}
        <button type="button" className="atlas-pill-btn atlas-list-toggle"
          aria-label={compact ? "Return to canvas" : "Compact list"} title={compact ? "Return to canvas" : "Compact list"}
          onClick={() => { setMore(false); onToggleList(); }}>
          {compact ? <><GitFork size={16} aria-hidden />Canvas</> : <><List size={16} aria-hidden />{showListLabel && "Compact"}</>}
        </button>
        {!compact && <>
          <button ref={moreTrigger} type="button" className="atlas-pill-btn" title="More canvas tools" aria-label="More canvas tools"
            aria-expanded={more} onClick={() => { if (!more && mapOpen) setMapChoice(false); setMore(!more); }}><Ellipsis size={16} /></button>
          {more && <div ref={moreTools} className="dock-extra-tools" role="group" aria-label="More canvas tools">
            <Tool label="Tile tasks" glyph={Grid2X2} pressed={!!tiles}
              hint={tiles ? "Return to dependency graph" : "Tile tasks"} onClick={onToggleTiles} />
            <Tool label="Related nodes" glyph={GitFork} pressed={isolated} unavailable={!selectedTaskId}
              hint={!selectedTaskId ? "Toggle related nodes · Locate a task in Search first (Shift+Enter)" : isolated ? "Toggle related nodes · Show all tasks" : "Toggle related nodes · Focus related tasks"}
              onClick={onIsolateSelected} />
            <Tool label="Arrange tasks" glyph={ListRestart}
              hint={hasManualPositions ? "Arrange tasks and reset manual positions" : "Arrange tasks"} onClick={onArrange} />
            <span className="atlas-floating-divider" aria-hidden />
            <Tool label={fullscreenLabel} glyph={fullscreen ? Minimize2 : Maximize2} onClick={toggleFullscreen}
              unavailable={!document.fullscreenEnabled} />
          </div>}
        </>}
      </div>
      {mapOpen && bounds !== null && (
        <AtlasMinimap filteredOutIds={filteredOutIds} selected={selectedTaskId} onLocate={onLocate} tiles={tiles} nodes={nodes} positions={positions} bounds={bounds} nodeCount={nodes.length}
          viewWorld={viewWorld} onPanTo={onPanTo} onClose={closeMap} />
      )}
    </div>
  );
}
