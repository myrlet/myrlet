import { useCallback, useState, type RefObject } from "react";
import type { AtlasView } from "../workAtlasLayout";
import { cardWidthFor, type AtlasCardMetrics } from "./atlasProjection";
import { MAX_SCALE, ZOOM_FACTOR, centerOnWorldPoint, type AtlasViewportSize } from "./atlasViewport";
import type { useAtlasViewport } from "./useAtlasViewport";

export function useAtlasCameraActions(
  { view, setView, zoomTo, flyTo }: ReturnType<typeof useAtlasViewport>,
  stageRef: RefObject<HTMLElement | null>,
  viewport: AtlasViewportSize,
  metrics: AtlasCardMetrics,
) {
  const [cardZoom, setCardZoom] = useState<{ id: string; target: AtlasView } | null>(null);
  // Panning, wheel zoom and other camera changes leave the focused frame.
  const zoomedId = cardZoom && view.scale === cardZoom.target.scale &&
    view.panX === cardZoom.target.panX && view.panY === cardZoom.target.panY ? cardZoom.id : null;
  const zoomToCard = useCallback((id: string, x: number, y: number) => {
    const stage = stageRef.current;
    if (!stage || !stage.clientHeight) return;
    // A focused card stays fully inside short stages and clear of the Fit controls.
    const scale = Math.min(MAX_SCALE, (stage.clientHeight - 48) / metrics.standardHeight, (stage.clientWidth - 48) / cardWidthFor(metrics, id));
    if (scale <= 0) return;
    setCardZoom({ id, target: { scale, panX: stage.clientWidth / 2 - x * scale, panY: stage.clientHeight / 2 - y * scale } });
    flyTo(x, y, scale);
  }, [flyTo, metrics, stageRef]);

  const zoomIn = useCallback(() => zoomTo((scale) => scale * ZOOM_FACTOR), [zoomTo]);
  const zoomOut = useCallback(() => zoomTo((scale) => scale / ZOOM_FACTOR), [zoomTo]);

  const panToWorldPoint = useCallback(
    (point: { x: number; y: number }) => {
      setView((previous) =>
        centerOnWorldPoint(previous, point.x, point.y, viewport.width, viewport.height),
      );
    },
    [setView, viewport.height, viewport.width],
  );

  const onReveal = useCallback((dx: number, dy: number) => setView(previous => ({
    ...previous, panX: previous.panX + dx, panY: previous.panY + dy,
  })), [setView]);
  return { zoomedId, zoomToCard, zoomIn, zoomOut, panToWorldPoint, onReveal };
}
