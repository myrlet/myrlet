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

import { useState } from "react";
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

function markerId(kind: AtlasEdgeKind, tone: EdgeTone, highlighted: boolean): string {
  const solid = kind === "parent";
  if (highlighted || tone === "running") {
    return solid ? "atlas-arrow-solid-running" : "atlas-arrow-open-running";
  }
  if (tone === "blocked") {
    return solid ? "atlas-arrow-solid-blocked" : "atlas-arrow-open-blocked";
  }
  return solid ? "atlas-arrow-solid" : "atlas-arrow-open";
}

const edgePillText = (kind: AtlasEdgeKind): string | null =>
  kind === "dependency" ? "dep" : kind === "source" ? "retry" : null;

function AtlasEdgeMarkers() {
  return (
    <defs>
      <marker id="atlas-arrow-solid" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="6.5" markerHeight="6.5" orient="auto">
        <path d="M0 0 L8 4 L0 8 Z" fill="var(--text-muted)" />
      </marker>
      <marker id="atlas-arrow-solid-running" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto">
        <path d="M0 0 L8 4 L0 8 Z" fill="var(--atlas-running-blue)" />
      </marker>
      <marker id="atlas-arrow-solid-blocked" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto">
        <path d="M0 0 L8 4 L0 8 Z" fill="var(--atlas-edge-dependency)" />
      </marker>
      <marker id="atlas-arrow-open" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="6.5" markerHeight="6.5" orient="auto">
        <path d="M1 1 L7 4 L1 7" fill="none" stroke="var(--text-muted)" strokeWidth="1.3" />
      </marker>
      <marker id="atlas-arrow-open-running" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto">
        <path d="M1 1 L7 4 L1 7" fill="none" stroke="var(--atlas-running-blue)" strokeWidth="1.4" />
      </marker>
      <marker id="atlas-arrow-open-blocked" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto">
        <path d="M1 1 L7 4 L1 7" fill="none" stroke="var(--atlas-edge-dependency)" strokeWidth="1.5" />
      </marker>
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

export function AtlasEdgeLayer({ width, height, edges, subgraph, traceFrom }: AtlasEdgeLayerProps) {
  const [hoveredEdgeKey, setHoveredEdgeKey] = useState<string | null>(null);
  // Several routes can share a port. Trace it only once, and keep high-degree
  // nodes quiet. Only inspection triggers a walk, never a status change.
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
        const highlighted = subgraph !== null && subgraph.edgeKeys.has(edge.key);
        const dimmed = subgraph !== null && !highlighted;
        const tone = edgeTone(edge);
        const pillText = edgePillText(edge.kind);
        const pillWidth = pillText === null ? 0 : pillText.length * 5.6 + 12;

        const strokeColor =
          highlighted || tone === "running"
            ? "var(--atlas-running-blue)"
            : tone === "blocked"
              ? "var(--atlas-edge-dependency)"
              : "var(--text-muted)";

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
              markerEnd={`url(#${markerId(edge.kind, tone, highlighted)})`}
            />

            {/* A wider transparent hit path reveals the relationship label on
                edge hover only, never on card hover. */}
            <path
              d={edge.path}
              fill="none"
              stroke="transparent"
              strokeWidth={16}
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

            {/* Connection port dots on DAG nodes (never rendered for standalone tasks) */}
            <g className="atlas-port" opacity={dimmed ? 0.28 : 1} aria-hidden="true">
              <circle
                className="atlas-port-dot"
                data-tone={highlighted ? "running" : tone}
                cx={edge.sourceX}
                cy={edge.sourceY}
                r={3.5}
                fill={strokeColor}
              />
              <circle
                className="atlas-port-dot"
                data-tone={highlighted ? "running" : tone}
                cx={edge.targetX}
                cy={edge.targetY}
                r={3.5}
                fill={strokeColor}
              />
            </g>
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
