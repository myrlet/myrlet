/**
 * Edge emphasis: the board is quiet by default, the selected Task's lineage is
 * emphasized, and unrelated edges recede while a selection is held.
 */

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { AtlasEdge } from "../workAtlasLayout";
import { AtlasEdgeLayer, AtlasEdgeMarkers } from "./AtlasEdges";

afterEach(cleanup);

function edge(key: string, sourceId: string, targetId: string): AtlasEdge {
  return {
    key,
    kind: "dependency",
    sourceId,
    targetId,
    sourceStatus: "queued",
    targetStatus: "queued",
    path: "M 0 0 L 10 10",
    labelX: 5,
    labelY: 5,
    sourceX: 0,
    sourceY: 0,
    targetX: 10,
    targetY: 10,
  };
}

const EDGES = [edge("dependency:a->b", "a", "b"), edge("dependency:c->d", "c", "d")];

function edgePaths(container: HTMLElement): SVGPathElement[] {
  return Array.from(container.querySelectorAll<SVGPathElement>("path.atlas-edge"));
}

describe("AtlasEdgeLayer emphasis", () => {
  it("keeps ordinary routes readable but below highlighted opacity", () => {
    const { container } = render(
      <AtlasEdgeLayer width={100} height={100} edges={EDGES} subgraph={null} />,
    );
    fireEvent.pointerEnter(container.querySelector("[marker-end]")!);
    expect(container.querySelector(".atlas-edge-label")?.textContent).toBe("dep");
    for (const path of edgePaths(container)) {
      expect(Number(path.getAttribute("opacity"))).toBeCloseTo(0.8, 2);
      expect(path.getAttribute("data-highlighted")).toBeNull();
      expect(path.getAttribute("data-dimmed")).toBeNull();
    }
  });

  it("shares one arrow at a common endpoint and keeps it on the highlighted route", () => {
    const { container } = render(
      <AtlasEdgeLayer width={100} height={100} edges={EDGES}
        subgraph={{ nodeIds: new Set(["c", "d"]), edgeKeys: new Set([EDGES[1].key]) }} />,
    );
    expect(container.querySelectorAll(".atlas-port-dot")).toHaveLength(1);
    expect(container.querySelectorAll("[marker-end]")).toHaveLength(1);
    expect(container.querySelector("[marker-end]")?.parentElement).toBe(edgePaths(container)[1].parentElement);
  });

  it.each([.45, 1, 1.3])("keeps the arrow box at ten screen pixels at scale %s", scale => {
    const { container } = render(<AtlasEdgeMarkers scale={scale} />);
    const marker = container.querySelector("marker")!;
    expect(marker.getAttribute("markerUnits")).toBe("userSpaceOnUse");
    expect(Number(marker.getAttribute("markerWidth")) * scale).toBeCloseTo(10);
  });

  it("emphasizes the selected lineage and recedes unrelated edges", () => {
    const { container } = render(
      <AtlasEdgeLayer
        width={100}
        height={100}
        edges={EDGES}
        subgraph={{ nodeIds: new Set(["a", "b"]), edgeKeys: new Set(["dependency:a->b"]) }}
      />,
    );
    const [selected, unrelated] = edgePaths(container);
    expect(selected?.getAttribute("data-highlighted")).toBe("true");
    expect(Number(selected?.getAttribute("opacity"))).toBe(1);
    expect(unrelated?.getAttribute("data-dimmed")).toBe("true");
    expect(Number(unrelated?.getAttribute("opacity"))).toBeCloseTo(0.14, 2);
  });
});
