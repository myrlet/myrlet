/**
 * Board relationship rendering for the three real Hub edges, with living
 * status-aware styling and connection port dots on DAG nodes only.
 *
 * - Upstream -> Running or Starting: muted blue dashed stroke.
 * - Upstream -> Held: crisp amber dashed stroke calling out the block.
 * - Terminal (Finished / Cancelled / Group finished): calm muted gray receding into background.
 * - A coordination group never reads as running or blocked itself.
 * - Port dots appear exclusively at endpoints of real edges (never on
 *   standalone tasks).
 */

import { memo, useState } from "react";
import { TrailAnt } from "../TrailAnt";

import { executionStatusOf, isTaskTerminal } from "../../model/taskState";
import type { AtlasEdge, AtlasEdgeKind, AtlasSubgraph } from "../workAtlasLayout";

type EdgeTone = "running" | "blocked" | "terminal" | "default";

function edgeTone(edge: AtlasEdge): EdgeTone {
  const target = executionStatusOf(edge.targetState);
  if (target === "running" || target === "starting") return "running";
  if (target === "held") return "blocked";
  if (isTaskTerminal(edge.targetState) || executionStatusOf(edge.sourceState) === "cancelled") {
    return "terminal";
  }
  return "default";
}

const colors = {
  running: "var(--atlas-running-blue)",
  blocked: "var(--atlas-edge-dependency)",
  terminal: "var(--text-muted)",
  default: "var(--text-muted)",
};

const edgePillText = (kind: AtlasEdgeKind): string | null =>
  kind === "dependency" ? "dep" : kind === "source" ? "retry" : null;

function AtlasEdgeMarkers() {
  return (
    <defs>
      {Object.entries(colors).map(([tone, color]) => (
        <marker key={tone} id={`atlas-arrow-${tone}`} viewBox="0 0 12 12" markerUnits="userSpaceOnUse"
          refX="6" refY="6" markerWidth="12" markerHeight="12" orient="auto">
          <path d="M2 1.75 7 6 2 10.25 M2 6 H6.5" stroke={color} strokeWidth="1.9"
            strokeLinecap="round" strokeLinejoin="round" fill="none" />
        </marker>
      ))}
    </defs>
  );
}

interface AtlasEdgeLayerProps {
  readonly width: number;
  readonly height: number;
  readonly edges: readonly AtlasEdge[];
  readonly subgraph: AtlasSubgraph | null;
  readonly traceFrom?: string | null;
}

export function AtlasEdgeLayerView({ width, height, edges, subgraph, traceFrom }: AtlasEdgeLayerProps) {
  const [hoveredEdgeKey, setHoveredEdgeKey] = useState<string | null>(null);
  // Paint each shared port once. Give the inspected path priority so a quiet
  // sibling cannot cover its arrow, even when their last segments coincide.
  const sources = new Map<string, AtlasEdge>();
  const targets = new Map<string, AtlasEdge>();
  const priority = (edge: AtlasEdge) => edge.key === hoveredEdgeKey ? 2 : subgraph?.edgeKeys.has(edge.key) ? 1 : 0;
  function claim(ports: Map<string, AtlasEdge>, key: string, edge: AtlasEdge) {
    const current = ports.get(key);
    if (!current || priority(edge) > priority(current)) ports.set(key, edge);
  }
  for (const edge of edges) {
    claim(sources, `${edge.sourceX},${edge.sourceY}`, edge);
    claim(targets, `${edge.targetX},${edge.targetY}`, edge);
  }
  const traced: AtlasEdge[] = [];
  if (traceFrom && subgraph && !hoveredEdgeKey) {
    for (const edge of edges) {
      if (edge.targetId !== traceFrom && edge.sourceId !== traceFrom) continue;
      if (!subgraph.edgeKeys.has(edge.key)) continue;
      if (traced.some(other => other.targetX === edge.targetX && other.targetY === edge.targetY)) continue;
      traced.push(edge);
      if (traced.length === 3) break;
    }
  }
  return (
    <svg
      className="atlas-edges"
      width={Math.max(1, width)}
      height={Math.max(1, height)}
      aria-hidden="true"
      style={{ position: "absolute", left: 0, top: 0, zIndex: "var(--z-canvas)", overflow: "visible", pointerEvents: "none" }}
    >
      <AtlasEdgeMarkers />
      {edges.map((edge) => {
        const highlighted = hoveredEdgeKey === edge.key || !!subgraph?.edgeKeys.has(edge.key);
        const dimmed = subgraph !== null && !highlighted;
        const tone = edgeTone(edge);
        const pillText = edgePillText(edge.kind);
        const pillWidth = pillText === null ? 0 : pillText.length * 5.6 + 12;

        const ink = highlighted ? "running" : tone;
        const strokeColor = colors[ink];
        const portOpacity = dimmed ? 0.18 : highlighted ? 1 : tone === "terminal" ? 0.68 : 0.8;
        const strokeWidth =
          highlighted
            ? 2
            : tone === "running"
              ? 1.85
              : tone === "blocked"
                ? 1.85
                : tone === "terminal"
                  ? 1.35
                  : 1.5;

        const dashArray =
          tone === "running"
            ? "7 5"
            : tone === "blocked" || edge.kind === "dependency"
              ? "6 4"
              : edge.kind === "source"
                ? "2 4"
                : undefined;

        const baseOpacity =
          dimmed
            ? 0.14
            : highlighted
              ? 1
              : tone === "running"
                ? 0.6
                : tone === "blocked"
                  ? 0.55
                  : tone === "terminal"
                    ? 0.26
                    : 0.35;

        return (
          <g key={edge.key} data-edge-tone={tone}>
            <path
              className="atlas-edge"
              data-kind={edge.kind}
              data-tone={tone}
              data-highlighted={highlighted ? "true" : undefined}
              data-dimmed={dimmed ? "true" : undefined}
              data-hovered={hoveredEdgeKey === edge.key ? "true" : undefined}
              d={edge.path}
              fill="none"
              stroke={strokeColor}
              strokeWidth={strokeWidth}
              strokeDasharray={dashArray}
              opacity={baseOpacity}
            />

            {/* The hit path carries the arrow so its opacity stays independent
                of the dashed line. Only a direct hover reveals the label. */}
            <path
              d={edge.path}
              fill="none"
              stroke="transparent"
              strokeWidth={16}
              opacity={portOpacity}
              markerEnd={targets.get(`${edge.targetX},${edge.targetY}`) === edge ? `url(#atlas-arrow-${ink})` : undefined}
              style={{ pointerEvents: "stroke", cursor: pillText === null ? "default" : "help" }}
              onPointerDown={(event) => event.stopPropagation()}
              onPointerEnter={() => setHoveredEdgeKey(edge.key)}
              onPointerLeave={() =>
                setHoveredEdgeKey((current) => (current === edge.key ? null : current))
              }
            />

            {hoveredEdgeKey === edge.key && pillText !== null ? (
              <g className="atlas-edge-label" data-highlighted="true">
                <rect
                  className="atlas-edge-pill"
                  x={edge.labelX - pillWidth / 2}
                  y={edge.labelY - 7}
                  width={pillWidth}
                  height={14}
                  rx={7}
                  ry={7}
                  fill="var(--bg-canvas)"
                  stroke="var(--border-subtle)"
                  strokeWidth={1}
                />
                <text x={edge.labelX} y={edge.labelY} textAnchor="middle" dominantBaseline="middle">
                  {pillText}
                </text>
              </g>
            ) : null}

            {sources.get(`${edge.sourceX},${edge.sourceY}`) === edge && (
              <circle className="atlas-port-dot" cx={edge.sourceX} cy={edge.sourceY} r={2.5}
                fill={strokeColor} opacity={portOpacity} />
            )}
          </g>
        );
      })}
      {traced.map(edge => (
        <g className="atlas-trail" key={`${traceFrom}-${edge.key}`} style={{ offsetPath: `path("${edge.path}")` }}>
          <ellipse rx="10" ry="6.5" fill="var(--bg-canvas)" />
          <g transform="translate(-10.5 -7)"><TrailAnt /></g>
        </g>
      ))}
    </svg>
  );
}

export const AtlasEdgeLayer = memo(AtlasEdgeLayerView);
