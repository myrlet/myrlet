import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { formatCount, formatDuration, formatDurationMs } from "../../format";
import { isPlainKey } from "../../shared/ui/isPlainKey";

// Keep sub-second precision on short stages; round once before splitting minutes.
export const duration = (n: number) => n >= 10_000 ? formatDuration(0, n) : formatDurationMs(n) ?? "—";
export const percent = (n: number | null) => n == null ? "—" : `${Number((n * 100).toFixed(2))}%`;
export const count = (n: number | null) => n == null ? "—" : formatCount(Math.round(n * 100) / 100);
export const tokenCompact = (n: number | null) => {
  if (n == null || !Number.isFinite(n)) return "—";
  const rounded = Math.round(n);
  if (rounded >= 1_000_000) return `${(rounded / 1_000_000).toFixed(1)}M`;
  if (rounded >= 10_000) return `${Math.round(rounded / 1_000)}K`;
  if (rounded >= 1_000) return `${(rounded / 1_000).toFixed(1)}K`;
  return formatCount(rounded);
};
export const milliseconds = (n: number | null) => n == null ? "—" : (
  <span title={`${formatCount(Math.round(n))} ms`}>{duration(n)}</span>
);

export function navigate(event: KeyboardEvent, selector: string) {
  if (!isPlainKey(event)) return;
  const options = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>(selector));
  const index = options.indexOf(event.target as HTMLButtonElement);
  if (index === -1) return;
  const keys: Record<string, number> = { ArrowRight: index + 1, ArrowDown: index + 1, j: index + 1,
    ArrowLeft: index - 1, ArrowUp: index - 1, k: index - 1, Home: 0, End: options.length - 1 };
  if (!(event.key in keys)) return;
  event.preventDefault();
  options[(keys[event.key] + options.length) % options.length].focus();
}

type Column = { label: string } & (
  | { format?: (value: number) => string; ratioInk?: never }
  | { ratioInk: "input" | "output" | "cache"; format?: never }
);
type Row = {
  id?: string;
  name: string;
  note?: string;
  strip?: ReactNode;
  values: (number | null)[];
  facts: [string, ReactNode][];
  records?: false | (() => ReactNode);
};
const rowKey = (row: Row) => row.id ?? row.name;

/** The DOM carries labels and exact values. SVG ink is redundant, so text can
 * reflow instead of shrinking or colliding when the available width changes. */
export function Comparison({ label, columns, rows, children }: {
  label: string; columns: Column[]; rows: Row[]; children?: ReactNode;
}) {
  const [preview, setPreview] = useState<string>();
  const [pinned, pin] = useState<{ key: string; keyboard: boolean }>();
  const [stop, setStop] = useState<string>();
  const selected = rows.find(row => rowKey(row) === pinned?.key);
  const current = rows.find(row => rowKey(row) === preview) ?? selected ?? rows[0];
  const tabStop = rows.find(row => rowKey(row) === stop) ?? rows[0];
  const recordsId = useId();
  const heading = useRef<HTMLHeadingElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    // Keyboard activation skips the rest of a potentially very long chart.
    if (pinned?.keyboard) heading.current?.focus();
  }, [pinned]);
  if (!current) return null;
  return <div className="metrics-split">
    <div>
      <div role="group" aria-label={label} className="metrics-chart" data-columns={columns.length}
        onKeyDown={e => navigate(e, ".metrics-row")}
        onMouseLeave={e => setPreview(e.currentTarget.contains(document.activeElement) ? stop : undefined)}>
        <div className="metrics-head" aria-hidden>
          <span>{label}</span>
          {columns.map(c => <span key={c.label}>{c.label}</span>)}
        </div>
        {rows.map(row => (
          <button type="button" className="metrics-row" key={rowKey(row)} aria-pressed={selected === row}
            ref={selected === row ? trigger : undefined} tabIndex={row === tabStop ? 0 : -1}
            aria-expanded={row.records ? selected === row : undefined}
            aria-controls={row.records && selected === row ? recordsId : undefined}
            data-preview={current === row || undefined}
            onMouseMove={() => setPreview(rowKey(row))} onFocus={() => { setPreview(rowKey(row)); setStop(rowKey(row)); }}
            onBlur={() => setPreview(undefined)}
            onClick={e => pin(selected === row ? undefined : { key: rowKey(row), keyboard: e.detail === 0 })}>
            <span className="metrics-name"><strong>{row.name}</strong> {row.note && <span>{row.note}</span>}{row.strip}</span>
            {columns.map(({ label, format = count, ratioInk }, i) => {
              const v = row.values[i];
              const value = ratioInk ? percent(v) : v == null ? "—" : format(v);
              return <span className="metrics-value" key={label}>
                <span>{label} </span>{value}
                {ratioInk && v != null && <svg aria-hidden width="100%" height="4">
                  <rect width={value} height="4" rx="2" fill={`var(--metric-${ratioInk})`} />
                </svg>}
              </span>;
            })}
          </button>
        ))}
      </div>
      {children}
    </div>
    <aside className="metrics-readout" aria-label="Metric readout" aria-live="polite">
      <h3>{current.name}</h3><p>{current.note}</p>
      <dl>{current.facts.map(([key, value]) => <div key={key}><dt>{key}</dt><dd>{value}</dd></div>)}</dl>
      <p>{current === selected ? "Select again to unpin." :
        current.records ? "Select a row to inspect records below." : "Select a row to pin its reading."}</p>
    </aside>
    {selected?.records && <section className="metrics-records" id={recordsId} aria-label="Selected records">
      <h3 tabIndex={0} ref={heading} onKeyDown={e => {
        if (e.key !== "Escape" || !isPlainKey(e)) return;
        e.stopPropagation();
        trigger.current?.focus();
        pin(undefined);
      }}>{selected.name} · {selected.note}<span className="visually-hidden"> · Escape to return to row</span></h3>
      {selected.records()}
    </section>}
  </div>;
}
