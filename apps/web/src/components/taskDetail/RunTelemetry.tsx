import { Copy } from "lucide-react";
import type { TaskRecord } from "../../api/types";
import { tokenCount } from "../../model/triage";
import { RUN_END_OUTCOME_LABELS, formatCount, formatTimestamp } from "../../format";
import { formatTokens, TokenBar } from "./TokenUsage";

/** Task-wide run facts stay visible when the reader switches tabs or filters Activity. */
export function RunTelemetry({ task, onCopyText }: {
  task: TaskRecord;
  onCopyText: (label: string, text: string) => void;
}) {
  const { run, rounds, claimedAtMs } = task;
  if (task.kind !== "execution" || (!run && !task.claimedWorkerId && !rounds.usage)) return null;
  const session = run?.sessionId;
  const tokens = tokenCount(rounds.usage);
  const hasCache = rounds.usage?.cacheReadTokens != null || rounds.usage?.cacheWriteTokens != null;
  const usageSummary = tokens === null ? (hasCache ? "Cache only" : null) : `${formatTokens(tokens)} tok`;
  const events = [
    ["Claimed", claimedAtMs], ["Started", run?.startedAtMs],
    ["Ended", run?.endedAtMs], ["Released", task.claimReleasedAtMs],
  ] as const;
  const times = events.flatMap(([label, ms]) => ms == null ? [] : [{ label, stamp: formatTimestamp(ms) }]);
  const date = times.length > 1 && times.every(({ stamp }) => stamp.slice(0, 10) === times[0].stamp.slice(0, 10))
    ? times[0].stamp.slice(0, 10) : null;
  const hasRun = times.length > 0 || run?.endOutcome || session;
  if (!hasRun && !usageSummary) return null;
  return (
    <section className="context-section" aria-label="Run details">
      {hasRun && <h3>Run{date && <span className="tabular">{date}</span>}</h3>}
      {hasRun && <dl className="context-values">
        {times.map(({ label, stamp }) => (
          <div key={label}><dt>{label}</dt><dd title={stamp}>{date ? stamp.slice(11) : stamp}</dd></div>
        ))}
        {run?.endOutcome && (
          <div><dt>Last harness turn</dt><dd>{RUN_END_OUTCOME_LABELS[run.endOutcome]}</dd></div>
        )}
        {session && (
          <div>
            <dt>Session</dt>
            <dd>
              <button type="button" className="bench-copy mono" aria-label="Copy harness session ID"
                title={session} onClick={() => onCopyText("Harness session ID", session)}>
                <span className="truncate">{session}</span><Copy size={12} aria-hidden />
              </button>
            </dd>
          </div>
        )}
      </dl>}
      {usageSummary && rounds.usage && <>
        <h3>Usage <span className="tabular" title={tokens === null ? undefined : `${formatCount(tokens)} tokens`}>{usageSummary}</span></h3>
        <TokenBar usage={rounds.usage} />
      </>}
    </section>
  );
}
