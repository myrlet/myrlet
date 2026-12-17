import type { TokenUsage } from "../../api/types";
import { tokenCount } from "../../model/triage";

const NUMBER_FMT = new Intl.NumberFormat("en-US");

const COMPACT = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumFractionDigits: 1,
});

export function formatTokens(value: number) {
  return (value < 1000 ? NUMBER_FMT : COMPACT).format(value);
}

function parts(usage: TokenUsage) {
  const active = [
    { label: "Input", value: usage.inputTokens ?? 0, color: "var(--usage-input)" },
    { label: "Output", value: usage.outputTokens ?? 0, color: "var(--usage-output)" },
    { label: "Reasoning", value: usage.reasoningTokens ?? 0, color: "var(--usage-reasoning)" },
  ].filter(({ value }) => value > 0);
  const cache = [
    { label: "Cache read", value: usage.cacheReadTokens, color: "" },
    { label: "Cache write", value: usage.cacheWriteTokens, color: "" },
  ].flatMap(part => part.value != null && (part.value > 0 || tokenCount(usage) === null)
    ? [{ ...part, value: part.value }] : []);
  return { active, cache };
}

export function TokenBar({ usage, compact }: { usage: TokenUsage; compact?: boolean }) {
  const { active, cache } = parts(usage);
  if (compact && active.length < 2) return null;
  if (!active.length && !cache.length) return null;
  return (
    <div className="usage-composition" aria-label="Token composition">
      {!!active.length && (
        <div className="usage-bar" aria-hidden="true">
          {active.map(({ label, value, color }) => (
            <span key={label} style={{ flexGrow: value, background: color }} />
          ))}
        </div>
      )}
      <dl className="grid grid-cols-[1fr_auto] gap-y-1 tabular-nums">
        {(compact ? active : [...active, ...cache]).map(({ label, value, color }) => (
          <div key={label} className={color ? "contents" : "usage-cache-line"}>
            <dt>
              {color && <i style={{ background: color }} />}
              {label}
            </dt>
            <dd className="text-right font-mono text-ink" title={NUMBER_FMT.format(value)}>
              {formatTokens(value)}
            </dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

function TokenRing({ active, total }: { active: ReturnType<typeof parts>["active"]; total: number }) {
  if (active.length < 2 || total <= 0) return null;
  let offset = 0;
  return (
    <svg aria-hidden="true" width="20" height="20" viewBox="0 0 24 24" fill="none">
      {active.map(({ label, value, color }) => {
        const share = 100 * value / total;
        const start = offset;
        offset += share;
        return <circle key={label} cx="12" cy="12" r="9" pathLength="100" transform="rotate(-90 12 12)"
          stroke={color} strokeWidth="5" strokeDasharray={`${share} ${100 - share}`} strokeDashoffset={-start} />;
      })}
    </svg>
  );
}

export function CardUsage({ usage, compact }: { usage: TokenUsage | null; compact?: boolean }) {
  const total = tokenCount(usage);
  if (!usage || total === null) return null;
  const { active } = parts(usage);
  const summary = active.map(({ label, value }) => `${label} ${NUMBER_FMT.format(value)}`).join(" · ");
  const title = `${NUMBER_FMT.format(total)} reported tokens${summary ? ` · ${summary}` : ""}`;
  return <span className="card-usage" title={title}>
    {!compact && <TokenRing active={active} total={total} />}
    <span aria-hidden>{formatTokens(total)} tok</span>
    <span className="visually-hidden">{title}</span>
  </span>;
}

/** Cache reads and writes have a separate scale and never contribute to the ring. */
export function RoundUsage({ usage }: { usage: TokenUsage | null }) {
  const total = tokenCount(usage);
  if (!usage) return <dd>Usage not reported</dd>;
  const { active, cache } = parts(usage);
  if (total === null) {
    if (!cache.length) return <dd>Usage not reported</dd>;
    return (
      <dd className="round-usage">
        {cache.map(({ label, value }) => (
          <span key={label} title={`${label} · ${NUMBER_FMT.format(value)} tokens`}>
            {label} {formatTokens(value)}
          </span>
        ))}
      </dd>
    );
  }
  return (
    <dd className="round-usage">
      <span className="round-usage-total" title={`${NUMBER_FMT.format(total)} tokens`}>
        <TokenRing active={active} total={total} />
        {formatTokens(total)} tok
      </span>
      {active.length > 1 && <span className="round-usage-key">
        {active.map(({ label, value, color }) => (
          <span key={label} title={`${label} · ${NUMBER_FMT.format(value)} tokens`}>
            <i aria-hidden style={{ background: color }} />{label}
            <strong>{formatTokens(value)}</strong>
          </span>
        ))}
      </span>}
    </dd>
  );
}
