import type { TokenUsage } from "../../api/types";
import { Tooltip } from "../../shared/ui/Tooltip";
import { tokenCount } from "../../model/triage";

const NUMBER_FMT = new Intl.NumberFormat("en-US");

const COMPACT = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumFractionDigits: 1,
});

export function formatTokens(value: number) {
  return (value < 1000 ? NUMBER_FMT : COMPACT).format(value);
}

interface UsagePart {
  readonly label: string;
  readonly value: number;
  readonly color: string;
  readonly note?: string;
}

/**
 * Per harness-integration.md, total = input + cacheRead + cacheWrite + output.
 * `reasoningTokens` is a detail subset of `outputTokens`, never added to total.
 */
function parts(usage: TokenUsage) {
  const reasoningNote =
    usage.reasoningTokens != null && usage.reasoningTokens > 0
      ? `incl. ${formatTokens(usage.reasoningTokens)} reasoning`
      : undefined;
  const segments: UsagePart[] = [
    { label: "Input", value: usage.inputTokens ?? 0, color: "var(--usage-input)" },
    { label: "Cache read", value: usage.cacheReadTokens ?? 0, color: "var(--usage-cache-read)" },
    { label: "Cache write", value: usage.cacheWriteTokens ?? 0, color: "var(--border-strong)" },
    { label: "Output", value: usage.outputTokens ?? 0, color: "var(--usage-output)", note: reasoningNote },
  ].filter(({ value }) => value > 0);
  return { segments, reasoningNote };
}

export function TokenBar({ usage, compact }: { usage: TokenUsage; compact?: boolean }) {
  const { segments } = parts(usage);
  if (compact && segments.length < 2) return null;
  if (!segments.length) return null;
  return (
    <div className="usage-composition" aria-label="Token composition">
      <div className="usage-bar" aria-hidden="true">
        {segments.map(({ label, value, color }) => (
          <span key={label} style={{ flexGrow: value, background: color }} />
        ))}
      </div>
      <dl className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-2 gap-y-1 tabular-nums">
        {segments.map(({ label, value, color, note }) => (
          <div key={label} className="contents">
            <dt className="min-w-0">
              <i style={{ background: color }} />
              <span className="min-w-0 break-words">
                {label}
                {note && <span className="text-muted"> ({note})</span>}
              </span>
            </dt>
            <dd className="whitespace-nowrap text-right font-mono text-ink" title={NUMBER_FMT.format(value)}>
              {formatTokens(value)}
            </dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

function TokenRing({ segments, total }: { segments: readonly UsagePart[]; total: number }) {
  if (segments.length < 2 || total <= 0) return null;
  let offset = 0;
  return (
    <svg aria-hidden="true" width="20" height="20" viewBox="0 0 24 24" fill="none">
      {segments.map(({ label, value, color }) => {
        const share = (100 * value) / total;
        const start = offset;
        offset += share;
        return (
          <circle
            key={label}
            cx="12"
            cy="12"
            r="9"
            pathLength="100"
            transform="rotate(-90 12 12)"
            stroke={color}
            strokeWidth="5"
            strokeDasharray={`${share} ${100 - share}`}
            strokeDashoffset={-start}
          />
        );
      })}
    </svg>
  );
}

export function CardUsage({ usage, compact, activeMs }: { usage: TokenUsage | null; compact?: boolean; activeMs?: number }) {
  const total = tokenCount(usage);
  if (!usage || total === null) return null;
  const { segments } = parts(usage);
  const summary = segments
    .map(({ label, value, note }) => `${label} ${NUMBER_FMT.format(value)}${note ? ` (${note})` : ""}`)
    .join(" · ");
  const title = `${NUMBER_FMT.format(total)} reported tokens${summary ? ` · ${summary}` : ""}`;
  const input = (usage.inputTokens ?? 0) + (usage.cacheReadTokens ?? 0) + (usage.cacheWriteTokens ?? 0);
  const hit = input && usage.cacheReadTokens != null && usage.inputTokens != null ? `${Math.round(usage.cacheReadTokens / input * 100)}%` : "—";
  return (
    <Tooltip label={<div className="token-tip"><strong>Cache hit {hit}</strong>{!!activeMs && ` · ${formatTokens(Math.round(total * 60000 / activeMs))} tok/min`}
      <TokenBar usage={usage} /></div>}>
    <span className="card-usage" tabIndex={compact ? undefined : 0} title={title}>
      <span aria-hidden>{formatTokens(total)}{hit === "—" ? " tok" : ` · ${hit}`}</span>
      {total > 0 && <span className="token-track" aria-hidden>
        <i style={{ flexGrow: usage.cacheReadTokens ?? 0 }} />
        <i style={{ flexGrow: (usage.inputTokens ?? 0) + (usage.cacheWriteTokens ?? 0) }} />
        <i style={{ flexGrow: usage.outputTokens ?? 0 }} />
      </span>}
      <span className="visually-hidden">{title}</span>
    </span></Tooltip>
  );
}

export function RoundUsage({ usage }: { usage: TokenUsage | null }) {
  const total = tokenCount(usage);
  if (!usage || total === null) return <dd>Usage not reported</dd>;
  const { segments } = parts(usage);
  return (
    <dd className="round-usage">
      <span className="round-usage-total" title={`${NUMBER_FMT.format(total)} tokens`}>
        <TokenRing segments={segments} total={total} />
        {formatTokens(total)} tok
      </span>
      {segments.length > 1 && (
        <span className="round-usage-key">
          {segments.map(({ label, value, color, note }) => (
            <span key={label} title={`${label} · ${NUMBER_FMT.format(value)} tokens${note ? ` (${note})` : ""}`}>
              <i aria-hidden style={{ background: color }} />
              {label}
              <strong>{formatTokens(value)}</strong>
              {note && <span className="text-muted">({note})</span>}
            </span>
          ))}
        </span>
      )}
    </dd>
  );
}
