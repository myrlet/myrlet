import { Clock3, Copy, Timer } from "lucide-react";
import type { TokenUsage } from "../../../api/types";
import { TokenBar } from "../TokenUsage";
import { formatCount, formatDurationMs } from "../../../format";
import { SurfaceCard } from "../../../shared/ui/SurfaceCard";
import { executionChips, type TimeBreakdown, type TokenUsageSummary } from "./contextFacts";

/** Execution timing, token usage and execution detail rows for the context sidebar. */
export function ContextBottom({
  timing,
  usageSummary,
  highContextPressure,
  execChips,
  live,
  active,
  duration,
  sameTime,
  showTimesCard,
  showUsageCard,
  onCopyTaskId,
  usage,
}: {
  readonly timing: TimeBreakdown | null;
  readonly usageSummary: TokenUsageSummary;
  readonly highContextPressure: boolean;
  readonly execChips: ReturnType<typeof executionChips>;
  readonly live: boolean;
  readonly active: string | null;
  readonly duration: string | null;
  readonly sameTime: boolean;
  readonly showTimesCard: boolean;
  readonly showUsageCard: boolean;
  readonly onCopyTaskId: () => void;
  readonly usage: TokenUsage | null;
}) {
  if (!(showTimesCard || showUsageCard || execChips.length > 0)) return null;
  return (
    <div className="context-bottom">
      {showTimesCard && (
        <SurfaceCard tone="flat" className="context-metric-card" label="Execution timing">
          <dl className="context-times tabular">
            {active && <div title={sameTime ? "Active time and recorded duration at display precision" : "Measured execution across rounds"}>
              <dt><Timer size={13} aria-hidden /> {sameTime ? "Active time & duration" : "Active time"}</dt>
              <dd>{active}</dd>
            </div>}
            {!sameTime && duration && (
              <div title={live ? "Time since the claim, including idle time" : "Recorded duration"}>
                <dt><Clock3 size={13} aria-hidden /> {live ? "Elapsed" : "Duration"}</dt>
                <dd>{duration}</dd>
              </div>
            )}
          </dl>
          {timing && (
            <div className="context-time-split" aria-label="Observed time breakdown">
              <div className="context-time-ticks" aria-hidden="true">
                {timing.ticks.map((color, idx) => (
                  <i key={idx} style={{ background: color }} />
                ))}
              </div>
              <ul className="context-time-split-cols">
                {timing.parts.map(({ label, ms, pct, color }) => (
                  <li key={label} style={{ borderColor: color }} title={`${label} · ${formatDurationMs(ms)} (${pct}%)`}>
                    <strong className="mono">{formatDurationMs(ms)}</strong>
                    <span>{label} {pct}%</span>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </SurfaceCard>
      )}
      {showUsageCard && usage && (
        <SurfaceCard tone="flat" className="context-metric-card" label="Token usage">
          <div className="context-metric-head">
            <span className="context-metric-label">Token usage</span>
            <span className="context-metric-total mono tabular" title={usageSummary.tokens === null ? undefined : `${formatCount(usageSummary.tokens)} tokens`}>
              {usageSummary.summary}{usageSummary.cacheHitPct != null ? ` · ${usageSummary.cacheHitPct}% cache` : ""}
            </span>
          </div>
          <div className="context-token-wrap" data-pressure={highContextPressure || undefined}>
            <TokenBar usage={usage} />
          </div>
          {highContextPressure && (
            <div className="context-pressure-note flex items-center justify-between gap-2">
              <span>High context pressure · consider starting a fresh Task</span>
              <button
                type="button"
                className="bench-copy"
                onClick={onCopyTaskId}
              >
                <Copy size={11} aria-hidden /> ID
              </button>
            </div>
          )}
        </SurfaceCard>
      )}
      {execChips.length > 0 && (
        <dl className="context-exec-facts tabular" aria-label="Execution details">
          {execChips.map(chip => (
            <div key={`${chip.label}:${chip.value}`}>
              <dt>{chip.label}</dt>
              <dd className={chip.mono ? "mono" : undefined}>{chip.value}</dd>
            </div>
          ))}
        </dl>
      )}
    </div>
  );
}
