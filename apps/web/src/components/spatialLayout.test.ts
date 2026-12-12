/**
 * Canvas layout and camera helpers: the width-aware standalone grid, the
 * smallest reveal pan that clears the Inspector, and the readable first frame.
 */

import { describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../api/types";
import { makeSnapshot } from "../test/fixtures";
import {
  MAX_STANDALONE_COLUMNS,
  buildSpatialLayout,
} from "./spatialLayout";
import {
  computeAtlasEdges,
  NODE_HEIGHT,
  NODE_WIDTH,
  type AtlasView,
} from "./workAtlasLayout";
import {
  ATLAS_EDGE_CLEARANCE,
  MIN_FIT_SCALE,
  MINIMAP_WIDTH, MINIMAP_HEIGHT,
  minimapPointFor, minimapRectFor, minimapScaleFor, worldPointFromMinimap,
  MIN_SCALE,
  clampViewToBounds,
  fitWholeAtlas,
  initialAtlasView,
  revealTaskInView,
  standaloneColumnsFor,
} from "./atlas/atlasViewport";

const tasks = (count: number): SnapshotTaskSummary[] =>
  Array.from({ length: count }, (_, index) =>
    makeSnapshot(`task-${String(index).padStart(2, "0")}`, {
      status: "dispatched",
      createdAtMs: index,
    }),
  );

describe("standaloneColumnsFor", () => {
  it("uses the desktop width and never exceeds the column cap", () => {
    // 1440 stage minus overlays fits several 264px cards side by side.
    expect(standaloneColumnsFor(18, 1440)).toBeGreaterThanOrEqual(4);
    expect(standaloneColumnsFor(18, 100000)).toBe(MAX_STANDALONE_COLUMNS);
  });

  it("collapses to one column for a narrow stage or a single card", () => {
    expect(standaloneColumnsFor(18, NODE_WIDTH)).toBe(1);
    expect(standaloneColumnsFor(1, 1440)).toBe(1);
    expect(standaloneColumnsFor(18, 0)).toBe(1);
  });
});

describe("buildSpatialLayout standalone grid", () => {
  it("tiles independent tasks left-to-right and only grows height per row", () => {
    const layout = buildSpatialLayout(tasks(18), new Set(), 3);
    const xs = new Set(layout.nodes.map((node) => node.x));
    const ys = new Set(layout.nodes.map((node) => node.y));
    expect(xs.size).toBe(3);
    expect(ys.size).toBe(6);
    // The tallest card's bottom is the board height: six rows of cards and gaps.
    expect(layout.height).toBeGreaterThanOrEqual(6 * NODE_HEIGHT);
  });

  it("is a single column when given one, preserving the legacy order", () => {
    const layout = buildSpatialLayout(tasks(4), new Set(), 1);
    expect(new Set(layout.nodes.map((node) => node.x)).size).toBe(1);
    expect(new Set(layout.nodes.map((node) => node.y)).size).toBe(4);
  });

  it("keeps a real tree in its own frame instead of the standalone grid", () => {
    const parent = makeSnapshot("root", { status: "dispatched" });
    const child = makeSnapshot("child", { status: "dispatched", parentTaskId: "root", rootTaskId: "root" });
    const layout = buildSpatialLayout([parent, child, ...tasks(3)], new Set(), 3);
    expect(layout.groups).toHaveLength(1);
    expect(layout.standalone).toHaveLength(3);
    expect(layout.standaloneZone).not.toBeNull();
    // The framed tree sits above the standalone zone.
    const groupBottom = Math.max(...layout.groups.map((group) => group.y + group.height));
    const standaloneYs = layout.standalone.map((task) => layout.positions.get(task.id)?.y ?? 0);
    expect(Math.min(...standaloneYs)).toBeGreaterThan(groupBottom);
  });

  it("sizes the standalone zone to the columns and rows that are occupied", () => {
    const twoColumns = buildSpatialLayout(tasks(3), new Set(), 2).standaloneZone;
    const threeColumns = buildSpatialLayout(tasks(3), new Set(), 3).standaloneZone;
    const twoRows = buildSpatialLayout(tasks(4), new Set(), 2).standaloneZone;
    const threeRows = buildSpatialLayout(tasks(6), new Set(), 2).standaloneZone;

    expect(twoColumns).not.toBeNull();
    expect(threeColumns).not.toBeNull();
    // A partly filled second column does not inherit a third column's width.
    expect(twoColumns!.width).toBeLessThan(threeColumns!.width);
    // Height follows the rows that hold cards, not the column cap.
    expect(twoRows!.height).toBeLessThan(threeRows!.height);
  });
});

describe("buildSpatialLayout relation groups", () => {
  const dependencyPair = () => [
    makeSnapshot("upstream", { status: "finished", createdAtMs: 1 }),
    makeSnapshot("downstream", { status: "queued", dependencies: ["upstream"], createdAtMs: 2 }),
  ];
  const independent = (count: number) => tasks(count);

  it("groups dependency-linked Tasks instead of dropping them into the independent grid", () => {
    // Six Tasks chained by dependencies plus two independent Tasks: the linked
    // body must stay one framed group, never flattened into the independent
    // grid where only its one edge would cross arbitrary rows.
    const linked = [
      makeSnapshot("dep-a", { status: "finished", createdAtMs: 1 }),
      makeSnapshot("dep-b", { status: "finished", dependencies: ["dep-a"], createdAtMs: 2 }),
      makeSnapshot("dep-c", { status: "finished", dependencies: ["dep-b"], createdAtMs: 3 }),
      makeSnapshot("dep-d", { status: "queued", dependencies: ["dep-c"], createdAtMs: 4 }),
      makeSnapshot("dep-e", { status: "queued", dependencies: ["dep-d"], createdAtMs: 5 }),
      makeSnapshot("dep-f", { status: "queued", dependencies: ["dep-e"], createdAtMs: 6 }),
    ];
    const layout = buildSpatialLayout([...linked, ...independent(2)], new Set(), 3);
    expect(layout.groups).toHaveLength(1);
    expect(layout.groups[0].tasks.map((task) => task.id).sort()).toEqual(
      linked.map((task) => task.id).sort(),
    );
    expect(layout.standalone.map((task) => task.id).sort()).toEqual(["task-00", "task-01"]);
  });

  it("places each dependency upstream in an earlier column than its dependent", () => {
    const layout = buildSpatialLayout(dependencyPair(), new Set(), 3);
    const upstream = layout.positions.get("upstream")!;
    const downstream = layout.positions.get("downstream")!;
    expect(upstream.x).toBeLessThan(downstream.x);
    expect(upstream.y).toBe(downstream.y);
  });

  it("keeps a dependency edge inside its group frame and visible between the columns", () => {
    const pair = dependencyPair();
    const layout = buildSpatialLayout(pair, new Set(), 3);
    const [edge] = computeAtlasEdges(pair, layout.positions);
    expect(edge.kind).toBe("dependency");
    const frame = layout.groups[0];
    expect(edge.sourceX).toBeGreaterThanOrEqual(frame.x);
    expect(edge.targetX).toBeLessThanOrEqual(frame.x + frame.width);
  });

  it("keeps independent Tasks in a compact responsive grid, not inside a frame", () => {
    const layout = buildSpatialLayout(independent(4), new Set(), 3);
    expect(layout.groups).toHaveLength(0);
    expect(layout.standalone).toHaveLength(4);
    expect(layout.standaloneZone).not.toBeNull();
    // Balance four cards into two equal rows instead of a lone fourth card.
    expect(new Set(layout.nodes.map((node) => node.x)).size).toBe(2);
  });

  it("keeps an upstream anchor when a dependency group collapses", () => {
    const layout = buildSpatialLayout(dependencyPair(), new Set(["upstream"]), 3);
    const group = layout.groups[0];
    expect(group.collapsed).toBe(true);
    expect(group.rootId).toBe("upstream");
    expect(layout.nodes.map((node) => node.task.id)).toEqual(["upstream"]);
    expect(layout.nodes[0].task.status).toBe("finished");
  });

  it("is deterministic for the same Task list and collapse set", () => {
    const pair = dependencyPair();
    const first = buildSpatialLayout(pair, new Set(), 3);
    const second = buildSpatialLayout([...pair].reverse(), new Set(), 3);
    expect([...second.positions.entries()]).toEqual([...first.positions.entries()]);
  });
});

const VIEW: AtlasView = { panX: 100, panY: 50, scale: 1 };

describe("revealTaskInView", () => {
  it("does nothing when the card is already clear of the Inspector", () => {
    const card = { x: 0, y: 0 };
    const revealed = revealTaskInView(VIEW, card, { width: 1440, height: 800 }, 480);
    // Card right edge = 100 + 264, well clear of 1440 - 480 = 960.
    expect(revealed).toBe(VIEW);
  });

  it("pans only enough to move an overlapping card clear, keeping zoom", () => {
    const card = { x: 760, y: 0 }; // right edge 100 + 1024 = 1124 > 960
    const revealed = revealTaskInView(VIEW, card, { width: 1440, height: 800 }, 480);
    expect(revealed.scale).toBe(VIEW.scale);
    const cardRight = revealed.panX + card.x + NODE_WIDTH;
    expect(cardRight).toBeCloseTo(960, 5);
    expect(revealed.panY).toBe(VIEW.panY);
    // The pan is a leftward shift of exactly the overlap.
    expect(revealed.panX).toBeLessThan(VIEW.panX);
  });
});

describe("initialAtlasView readable first frame", () => {
  const bounds = { minX: 0, minY: 0, width: 1080, height: 700 };
  const noAnchors: readonly never[] = [];
  const positions = new Map([["root", { x: 0, y: 0 }]]);

  it("shows the whole board when it still reads at the floor scale", () => {
    const view = initialAtlasView(1440, 766, bounds, noAnchors, positions);
    expect(view.scale).toBeGreaterThanOrEqual(0.5);
    // Every corner of the board is inside the stage.
    expect(view.panX + bounds.width * view.scale).toBeLessThanOrEqual(1440);
  });

  it("shows every bound even when the fit falls below the manual zoom floor", () => {
    const tall = { minX: 0, minY: 0, width: 300, height: 4000 };
    const view = initialAtlasView(1440, 766, tall, noAnchors, positions);
    expect(view.scale).toBeLessThan(0.5);
    expect(view.scale).toBeGreaterThanOrEqual(MIN_FIT_SCALE);
    const fit = fitWholeAtlas(1440, 766, tall);
    expect(view.scale).toBeCloseTo(fit.scale, 5);
    // The bottom bound is inside the stage, not cropped by a readable floor.
    expect(view.panY + (tall.minY + tall.height) * view.scale).toBeLessThanOrEqual(766);
    expect(MIN_SCALE).toBeGreaterThan(MIN_FIT_SCALE);
  });

  it("agrees with Fit for every board that is not a narrow single-root frame", () => {
    const view = initialAtlasView(1440, 766, bounds, noAnchors, positions);
    const fit = fitWholeAtlas(1440, 766, bounds);
    expect(view.scale).toBeCloseTo(fit.scale, 5);
    expect(view.panX).toBeCloseTo(fit.panX, 5);
    expect(view.panY).toBeCloseTo(fit.panY, 5);
  });

  it("keeps the whole board on screen after an expanded History shrinks the stage", () => {
    const wide = { minX: 0, minY: 0, width: 1200, height: 900 };
    const roomy = initialAtlasView(1200, 900, wide, noAnchors, positions);
    const shorter = initialAtlasView(1200, 520, wide, noAnchors, positions);
    expect(shorter.scale).toBeLessThan(roomy.scale);
    expect(shorter.panY + wide.height * shorter.scale).toBeLessThanOrEqual(520);
  });
});

describe("clampViewToBounds", () => {
  const bounds = { minX: 0, minY: 0, width: 800, height: 600 };

  it("leaves a still-visible camera untouched", () => {
    const view = { panX: 100, panY: 60, scale: 1 };
    expect(clampViewToBounds(view, bounds, { width: 1200, height: 800 })).toBe(view);
  });

  it("keeps a 20px slice visible after panning the board off the right edge", () => {
    const offscreen = { panX: 1400, panY: 0, scale: 1.15 };
    const clamped = clampViewToBounds(offscreen, bounds, { width: 1200, height: 800 });
    const left = clamped.panX + bounds.minX * clamped.scale;
    expect(left).toBeCloseTo(1200 - ATLAS_EDGE_CLEARANCE, 5);
  });
});


describe("dependency routing between rows", () => {
  it.each([false, true])("uses the clear row gutter with the source below=%s", (reverse) => {
    const source = reverse ? "lower" : "upper";
    const target = reverse ? "upper" : "lower";
    const nodes = ["upper", "middle", "lower"].map(id => makeSnapshot(id, {
      status: "queued", dependencies: id === target ? [source] : [],
    }));
    const positions = new Map([
      ["upper", { x: 600, y: 0 }], ["middle", { x: 300, y: 0 }], ["lower", { x: 0, y: 150 }],
    ]);
    const [edge] = computeAtlasEdges(nodes, positions, { cardWidth: 260, heightFor: () => 130 });
    expect(edge.sourceY).toBe(reverse ? 150 : 130);
    expect(edge.targetY).toBe(reverse ? 134 : 146);
    expect(edge.labelY).toBe(140);
  });
});


describe("minimap coordinates", () => {
  it.each([[1500, 152], [264, 1600]])("centers a %d × %d layout and maps clicks back to the same world point", (width, height) => {
    const bounds = { minX: -80, minY: 32, width, height };
    const scale = minimapScaleFor(bounds);
    const center = { x: bounds.minX + width / 2, y: bounds.minY + height / 2 };
    const point = minimapPointFor(bounds, scale, center);
    expect(point.x).toBeCloseTo(MINIMAP_WIDTH / 2);
    expect(point.y).toBeCloseTo(MINIMAP_HEIGHT / 2);
    const restored = worldPointFromMinimap(bounds, scale, point.x, point.y);
    expect(restored.x).toBeCloseTo(center.x);
    expect(restored.y).toBeCloseTo(center.y);
    const frame = minimapRectFor(bounds, scale, { ...center, width: 40, height: 20 });
    expect(frame.left).toBeCloseTo(point.x);
    expect(frame.top).toBeCloseTo(point.y);
  });
});
