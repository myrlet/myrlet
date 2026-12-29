// @vitest-environment node

/**
 * Canvas layout and camera helpers: the width-aware standalone grid, the
 * edge clearance, and the readable first frame.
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
  NODE_HEIGHT, RUNNING_HEIGHT,
  FINISHED_HEIGHT,
  NODE_WIDTH,
} from "./workAtlasLayout";
import {
  ATLAS_EDGE_CLEARANCE,
  MIN_FIT_SCALE,
  MINIMAP_WIDTH, MINIMAP_HEIGHT,
  minimapPointFor, minimapRectFor, minimapScaleFor, worldPointFromMinimap,
  MIN_SCALE,
  clampViewToBounds,
  scaleAroundPoint,
  fitWholeAtlas,
  initialAtlasView,
  standaloneColumnsFor,
} from "./atlas/atlasViewport";

const tasks = (count: number): SnapshotTaskSummary[] =>
  Array.from({ length: count }, (_, index) =>
    makeSnapshot(`task-${String(index).padStart(2, "0")}`, {
      status: "running",
      createdAtMs: index,
    }),
  );

describe("standaloneColumnsFor", () => {
  it("uses the desktop width and never exceeds the column cap", () => {
    // 1440 stage minus overlays fits several 320px cards side by side.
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
    expect(layout.height).toBeGreaterThanOrEqual(6 * RUNNING_HEIGHT);
    expect(layout.height).toBeLessThan(6 * NODE_HEIGHT);
  });

  it("is a single column when given one, preserving the legacy order", () => {
    const layout = buildSpatialLayout(tasks(4), new Set(), 1);
    expect(new Set(layout.nodes.map((node) => node.x)).size).toBe(1);
    expect(new Set(layout.nodes.map((node) => node.y)).size).toBe(4);
  });

  it("keeps a real tree in its own frame instead of the standalone grid", () => {
    const parent = makeSnapshot("root", { status: "running" });
    const child = makeSnapshot("child", { status: "running", parentTaskId: "root", rootTaskId: "root" });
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
    makeSnapshot("downstream", { status: "queued", dependencies: [{ taskId: "upstream", condition: "finished" as const }], createdAtMs: 2 }),
  ];
  const independent = (count: number) => tasks(count);

  it("groups dependency-linked Tasks instead of dropping them into the independent grid", () => {
    // Six Tasks chained by dependencies plus two independent Tasks: the linked
    // body must stay one framed group, never flattened into the independent
    // grid where only its one edge would cross arbitrary rows.
    const linked = [
      makeSnapshot("dep-a", { status: "finished", createdAtMs: 1 }),
      makeSnapshot("dep-b", { status: "finished", dependencies: [{ taskId: "dep-a", condition: "finished" as const }], createdAtMs: 2 }),
      makeSnapshot("dep-c", { status: "finished", dependencies: [{ taskId: "dep-b", condition: "finished" as const }], createdAtMs: 3 }),
      makeSnapshot("dep-d", { status: "queued", dependencies: [{ taskId: "dep-c", condition: "finished" as const }], createdAtMs: 4 }),
      makeSnapshot("dep-e", { status: "queued", dependencies: [{ taskId: "dep-d", condition: "finished" as const }], createdAtMs: 5 }),
      makeSnapshot("dep-f", { status: "queued", dependencies: [{ taskId: "dep-e", condition: "finished" as const }], createdAtMs: 6 }),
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


describe("workflow, independent work and ended chains", () => {
  const chain = (id: string, length: number, ended: boolean) => Array.from({ length }, (_, i) =>
    makeSnapshot(`${id}-${i}`, {
      createdAtMs: i, status: ended ? "finished" : i ? "held" : "running",
      dependencies: i ? [{ taskId: `${id}-${i - 1}`, condition: "finished" }] : [],
    }));
  const fit = (width: number, height: number) => fitWholeAtlas(1440, 852, { minX: 0, minY: 0, width, height }).scale;

  it("keeps mixed states side by side when a separate row would only tie at the Fit ceiling", () => {
    const board = [makeSnapshot("waiting", { status: "queued" }), ...tasks(1)];
    const { nodes } = buildSpatialLayout(board, new Set(), 4, fit);
    expect(nodes[0].task.status).toBe("running");
    expect(nodes[1].y).toBe(nodes[0].y);
    expect(nodes[1].x).toBeGreaterThan(nodes[0].x);
  });

  it("uses a spare column beside a tall workflow on a laptop and packs ended chains below both", () => {
    const board = [
      ...tasks(4).map(t => makeSnapshot(t.id, { status: "finished" })),
      makeSnapshot("build", { status: "running", dependencies: tasks(4).map(t => ({ taskId: t.id, condition: "finished" as const })) }),
      makeSnapshot("review", { status: "held", dependencies: [{ taskId: "build", condition: "finished" }] }),
      makeSnapshot("idle-a", { status: "idle" }), makeSnapshot("idle-b", { status: "idle" }),
      ...[1, 2, 3, 4].flatMap(i => chain(`old-${i}`, 2, true)),
    ];
    const laptop = (width: number, height: number) => fitWholeAtlas(1366, 637, { minX: 0, minY: 0, width, height }).scale;
    const layout = buildSpatialLayout(board, new Set(), 4, laptop);
    const [workflow, ...ended] = layout.groups;
    const grid = layout.standaloneZone!;
    expect(grid.x).toBeGreaterThan(workflow.x + workflow.width);
    expect(layout.positions.get("build")!.y).toBe(layout.positions.get("idle-a")!.y);
    expect(ended.every(g => g.y >= Math.max(workflow.height, grid.y + grid.height))).toBe(true);
    expect(laptop(layout.width, layout.height)).toBeGreaterThanOrEqual(.85);
  });

  it("aligns independent work under the live chain and keeps the ended pair in the fourth column", () => {
    const independent = tasks(6).map((task, i) => makeSnapshot(task.id, { createdAtMs: i, status: i % 2 ? "running" : "idle" }));
    const board = [...chain("old", 2, true), ...independent, ...chain("live", 4, false)];
    const layout = buildSpatialLayout(board, new Set(), 4, fit);
    const [live, ended] = layout.groups;
    expect(live.ended).toBe(false);
    expect(ended.collapsed).toBe(true);
    expect(layout.nodes).toHaveLength(10);
    expect(fit(layout.width, layout.height)).toBeGreaterThan(.9);
    expect(layout.standalone.map(task => task.status)).toEqual(["running", "running", "running", "idle", "idle", "idle"]);
    expect(ended.x).toBe(layout.positions.get("live-3")!.x);
    expect(ended.x).toBeGreaterThan(layout.standaloneZone!.width);
    for (const [i, task] of layout.standalone.entries()) {
      const pos = layout.positions.get(task.id)!;
      expect(pos.x).toBe(layout.positions.get(`live-${i % 3}`)!.x);
      expect(pos.y).toBeGreaterThan(live.y + live.height);
    }
    expect(buildSpatialLayout(board.reverse(), new Set(), 4, fit).positions).toEqual(layout.positions);
    const expanded = buildSpatialLayout(board, new Set(), 4, fit, { expandedEnded: new Set([ended.rootId]) });
    expect(expanded.nodes).toHaveLength(12);
    expect(computeAtlasEdges(board, expanded.positions)).toHaveLength(4);
  });

  it("never overlaps frames when several chains, a large history and an uneven grid share the board", () => {
    const board = [...chain("live", 4, false), ...chain("next", 2, false), ...tasks(13),
      ...Array.from({ length: 19 }, (_, i) => chain(`done-${i}`, 2, true)).flat()];
    for (const width of [700, 1024, 1440, 2200]) {
      const layout = buildSpatialLayout(board, new Set(), standaloneColumnsFor(board.length, width), (w, h) =>
        fitWholeAtlas(width, 850, { minX: 0, minY: 0, width: w, height: h }).scale);
      const frames = [...layout.groups, layout.standaloneZone!];
      for (const [i, a] of frames.entries()) {
        expect(a.x + a.width).toBeLessThanOrEqual(layout.width);
        expect(a.y + a.height).toBeLessThanOrEqual(layout.height);
        for (const b of frames.slice(i + 1)) {
          expect(a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y).toBe(true);
        }
      }
    }
  });
});

describe("wide workflow layout", () => {
  const root = makeSnapshot("root");
  const branches = tasks(8).map(task => ({ ...task, parentTaskId: root.id, rootTaskId: root.id }));
  const gate = makeSnapshot("gate", { dependencies: branches.slice(0, 4).map(task => ({ taskId: task.id, condition: "finished" as const })) });
  const members = [root, ...branches, gate];
  const fit = (w: number, h: number) => (width: number, height: number) =>
    fitWholeAtlas(w, h, { width, height, minX: 0, minY: 0 }).scale;
  const desktop = fit(1440, 900);

  it("fits a tall sibling rank into two lanes while keeping dependency sources nearest the gate", () => {
    const wide = buildSpatialLayout(members, new Set(), 4, desktop);
    const narrow = buildSpatialLayout(members, new Set(), 2, fit(720, 1024));
    expect(wide.height).toBeLessThan(narrow.height * 0.6);
    // This stage fits two cards at 1:1, but four columns are much clearer at Fit.
    expect(buildSpatialLayout(members, new Set(), 2, fit(991, 796)).positions).toEqual(wide.positions);
    expect(buildSpatialLayout(members, new Set(), 4, fit(1400, 1900)).positions).toEqual(narrow.positions);
    expect(wide.nodes).toHaveLength(members.length);
    expect(new Set(wide.nodes.map(node => `${node.x}:${node.y}`)).size).toBe(members.length);
    const right = wide.positions.get(branches[0].id)!.x;
    const left = wide.positions.get(branches[7].id)!.x;
    expect(wide.positions.get(root.id)!.x).toBeLessThan(left);
    expect(left).toBeLessThan(right);
    expect(right).toBeLessThan(wide.positions.get(gate.id)!.x);
    expect(gate.dependencies.every((dependency) => wide.positions.get(dependency.taskId)!.x === right)).toBe(true);
    expect(buildSpatialLayout(members.slice().reverse(), new Set(), 4, desktop).positions).toEqual(wide.positions);
    expect(buildSpatialLayout(members, new Set([root.id]), 4, desktop).nodes.map(n => n.task.id)).toEqual([root.id]);
  });

  it("carries distant links through open row gaps, including after a sibling finishes", () => {
    const updated = members.map(task => task.id === branches[5].id
      ? makeSnapshot(task.id, { ...task, status: "finished" }) : task);
    const { positions } = buildSpatialLayout(updated, new Set(), 4, desktop);
    const edges = computeAtlasEdges(updated, positions);
    expect(edges).toHaveLength(12);
    const crossing = edges.filter(edge => edge.targetX - edge.sourceX > NODE_WIDTH);
    expect(crossing).toHaveLength(4);
    const above = positions.get(branches[5].id)!;
    const below = positions.get(branches[6].id)!;
    for (const edge of crossing) {
      expect(edge.labelY).toBeGreaterThan(above.y + FINISHED_HEIGHT);
      expect(edge.labelY).toBeLessThan(below.y);
    }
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

  it("fits the full atlas without a focus target even below the manual zoom floor", () => {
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

  it("agrees with Fit when the board fits at reading scale", () => {
    const view = initialAtlasView(1440, 766, bounds, noAnchors, positions, positions.get("root"));
    const fit = fitWholeAtlas(1440, 766, bounds);
    expect(view.scale).toBeCloseTo(fit.scale, 5);
    expect(view.panX).toBeCloseTo(fit.panX, 5);
    expect(view.panY).toBeCloseTo(fit.panY, 5);
  });

  it("frames a distant running task after History opens and leaves full overview to Fit", () => {
    const large = { minX: -100, minY: -200, width: 3200, height: 2100 };
    const focus = { x: 2700, y: 1600 };
    const view = initialAtlasView(1366, 397, large, noAnchors, positions, focus);
    expect(view.scale).toBe(.85);
    expect(view.panX + focus.x * view.scale).toBeGreaterThan(0);
    expect(view.panY + focus.y * view.scale).toBeGreaterThan(0);
    expect(view.panX + (focus.x + NODE_WIDTH) * view.scale).toBeLessThan(1366);
    expect(view.panY + (focus.y + NODE_HEIGHT) * view.scale).toBeLessThan(397 - 62);
    expect(fitWholeAtlas(1366, 397, large).scale).toBeLessThan(view.scale);
  });
});

it("preserves the pointer anchor and the zoom floor after a tiny Fit", () => {
  const view = { panX: -12, panY: 8, scale: 0.03125 };
  expect(scaleAroundPoint(view, 20, 24, 0.01)).toBe(view);
  expect(scaleAroundPoint(view, 20, 24, 0.125)).toEqual({ panX: -108, panY: -40, scale: 0.125 });
});

it("clamps both axes in stage pixels even when the stage is smaller than the clearance", () => {
  const view = { panX: 0, panY: 0, scale: 0.5 };
  const bounds = { minX: 4, minY: 60, width: 10, height: 10 };
  expect(clampViewToBounds(view, bounds, { width: 10, height: 10 }))
    .toEqual({ panX: 13, panY: -40, scale: 0.5 });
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
      status: "queued", dependencies: id === target ? [{ taskId: source, condition: "finished" as const }] : [],
    }));
    const positions = new Map([
      ["upper", { x: 600, y: 0 }], ["middle", { x: 300, y: 0 }], ["lower", { x: 0, y: 150 }],
    ]);
    const [edge] = computeAtlasEdges(nodes, positions, { cardWidth: 260, heightFor: () => 130 });
    expect(edge.sourceY).toBe(reverse ? 145 : 135);
    expect(edge.targetY).toBe(reverse ? 135 : 145);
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
