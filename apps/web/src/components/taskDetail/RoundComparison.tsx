import { useState } from "react";
import type { RoundSummary, TaskRecord } from "../../api/types";
import { formatDurationMs } from "../../format";
import { tokenCount } from "../../model/triage";
import { formatTokens } from "./TokenUsage";

export function RoundComparison({ rounds, task, open, autoExpand = false }: {
  rounds: readonly RoundSummary[]; task: TaskRecord; open: (round: number) => void;
  autoExpand?: boolean;
}) {
  const files = new Map<number, number>();
  let unknown = 0;
  for (const file of task.deliverable.artifacts) {
    const n = file.sourceRoundNumber;
    if (n == null) unknown++;
    else files.set(n, (files.get(n) ?? 0) + 1);
  }
  const rows = rounds.map(r => {
    const duration = r.endedAtMs != null && r.endedAtMs >= r.startedAtMs ? r.endedAtMs - r.startedAtMs : null;
    const count = files.get(r.number);
    return { n: r.number, values: [duration, tokenCount(r.usage), r.toolCallCount, count ?? (unknown ? null : 0)] };
  });
  const labels = ["Time", "Tokens", "Tools", "Files"];
  const peaks = labels.map((_, i) => rows.reduce((max, row) => Math.max(max, row.values[i] ?? 0), 0));
  // Missing values are not zero; a constant column has nothing to compare.
  const varies = peaks.map((peak, i) => rows.some(row => row.values[i] != null && row.values[i] !== peak));
  const [expanded, setExpanded] = useState(() => autoExpand &&
    [0, 1].some(column => rows.filter(row => row.values[column] != null).length >= 2));
  if (rounds.length < 2) return null;
  return <details className="round-compare-panel" open={expanded} onToggle={event => setExpanded(event.currentTarget.open)}>
    <summary>Compare rounds <span>{rounds.length} of {task.rounds.observed} loaded</span></summary>
    <div className="round-matrix tabular">
      <div><span>Round</span>{labels.map(label => <span key={label}>{label}</span>)}</div>
      {rows.map(({ n, values }) => <button type="button" key={n} onClick={() => open(n)}>
        <strong>R{n}</strong>
        {values.map((v, i) => <span key={labels[i]} title={`${labels[i]}: ${v == null ? "Not reported" : v + (i === 0 ? "ms" : "")}`}>
          {v == null ? "—" : i === 0 ? formatDurationMs(v) : i === 1 ? formatTokens(v) : v}
          {varies[i] && v != null && v > 0 && <i aria-hidden style={{ width: `${100 * v / peaks[i]}%` }} />}
        </span>)}
      </button>)}
    </div>
    <small>Each column scales to its loaded peak. — unavailable. Files count attributed artifacts only.
      {unknown > 0 && ` ${unknown} without a round.`}</small>
  </details>;
}
