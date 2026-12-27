// @vitest-environment node

import { describe, expect, it } from "vitest";
import { makeSnapshot } from "../../test/fixtures";
import { placementPriority } from "../spatialLayout";
import { cardWidthFor } from "./atlasProjection";
import { atlasFitArea, fitWholeAtlas } from "./atlasViewport";
import { tileBounds, tileDensity, tileTasks } from "./tiledLayout";

const tasks = Array.from({ length: 24 }, (_, i) => makeSnapshot(`task-${i}`, {
  status: i < 4 ? "running" : "idle", createdAtMs: i,
}));
const priorities = new Map(tasks.map(task => [task.id, placementPriority(task)]));

describe("tiled task canvas", () => {
  it.each([
    [1440, 852, 5, 3], [1440, 852, 6, 3], [1440, 852, 7, 4], [1440, 852, 8, 4],
    [1280, 752, 8, 4], [1366, 720, 8, 4], [1920, 1032, 10, 5],
  ])("uses the reading area at %i × %i for %i cards in %i columns", (width, height, count, columns) => {
    const { nodes, metrics, positions } = tileTasks(tasks.slice(0, count), priorities, { width, height });
    const area = atlasFitArea(width, height);
    const bounds = tileBounds(positions, metrics)!;
    expect(fitWholeAtlas(width, height, bounds).scale).toBe(1);
    expect(tileDensity(1, metrics)).toBe("expanded");
    expect(tileDensity(0.7, metrics)).toBe("regular");
    expect(nodes.filter(n => n.y === 0)).toHaveLength(columns);
    expect(bounds.height).toBeLessThanOrEqual(area.height);
    expect(nodes.map(n => n.task.id)).toEqual(tasks.slice(0, count).map(t => t.id));
    for (const y of new Set(nodes.map(n => n.y))) {
      const row = nodes.filter(n => n.y === y);
      let edge = 0;
      for (const node of row) {
        expect(node.x).toBeGreaterThanOrEqual(edge);
        edge = node.x + cardWidthFor(metrics, node.task.id);
      }
      expect(edge).toBeLessThanOrEqual(area.width);
      expect(area.width - edge).toBeLessThan(columns + 1);
    }
  });

  it("keeps telemetry in place and fits a dragged, wider last row", () => {
    const size = { width: 1440, height: 852 };
    const initial = tasks.slice(0, 5);
    const { positions, metrics } = tileTasks(initial, priorities, size);
    const changed = [makeSnapshot("task-0", { status: "idle", createdAtMs: 0 }), ...initial.slice(1)].reverse();
    expect(tileTasks(changed, priorities, size).positions).toEqual(positions);
    const moved = new Map(positions).set("task-4", { x: 900, y: 500 });
    expect(tileBounds(moved, metrics)).toEqual({ minX: 0, minY: 0, width: 1592, height: 877 });
    expect(tileBounds(new Map(), metrics)).toBeNull();
  });
});
