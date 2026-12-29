import { useState, type KeyboardEvent, type ReactNode } from "react";
import { formatCount, formatDuration, formatDurationMs } from "../../format";
import { isPlainKey } from "../../shared/ui/isPlainKey";

// Keep sub-second precision on short stages; round once before splitting minutes.
export const duration = (n: number) => n >= 10_000 ? formatDuration(0, n) : formatDurationMs(n) ?? "—";
export const percent = (n: number | null) => n == null ? "—" : `${Number((n * 100).toFixed(2))}%`;
export const count = (n: number | null) => n == null ? "—" : formatCount(Math.round(n * 100) / 100);
export const milliseconds = (n: number | null) => n == null ? "—" : `${formatCount(n)} ms`;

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

type Column = { label: string; format?: (value: number) => string; ink?: string };
type Row = {
  name: string;
  note?: string;
  strip?: ReactNode;
  values: (number | null)[];
  facts: [string, ReactNode][];
  records?: false | (() => ReactNode);
};

/** The DOM carries labels and exact values. SVG ink is redundant, so text can
 * reflow instead of shrinking or colliding when the available width changes. */
export function Comparison({ label, columns, rows, children }: {
  label: string; columns: Column[]; rows: Row[]; children?: ReactNode;
}) {
  const [preview, setPreview] = useState<number>();
  const [pinned, pin] = useState<number>();
  const [stop, setStop] = useState(0);
  const current = rows[preview ?? pinned ?? 0] ?? rows[0];
  const selected = pinned == null ? null : rows[pinned];
  const maxima = columns.map((_, i) => {
    const values = rows.map(r => r.values[i]).filter((v): v is number => v != null);
    return new Set(values).size > 1 ? Math.max(...values) : 0;
  });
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
        {rows.map((row, index) => (
          <button type="button" className="metrics-row" key={index} aria-pressed={pinned === index}
            tabIndex={index === Math.min(stop, rows.length - 1) ? 0 : -1}
            data-preview={current === row || undefined}
            onMouseEnter={() => setPreview(index)} onFocus={() => { setPreview(index); setStop(index); }}
            onBlur={() => setPreview(undefined)} onClick={() => pin(index === pinned ? undefined : index)}>
            <span className="metrics-name"><strong>{row.name}</strong> {row.note && <span>{row.note}</span>}{row.strip}</span>
            {columns.map(({ label, format = count, ink }, i) => {
              const v = row.values[i];
              return <span className="metrics-value" key={label}>
                <span>{label} </span>{v == null ? "—" : format(v)}
                {ink && maxima[i] > 0 && <svg aria-hidden width="100%" height="5">
                  {v != null && v > 0 && <rect width={`${100 * v / maxima[i]}%`} height="5" rx="2" fill={`var(--metric-${ink})`} />}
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
      <p>{current.records ? "Select a row to inspect records below." : "Select a row to pin its reading."}</p>
    </aside>
    {selected?.records && <section className="metrics-records" aria-label="Selected records">
      <h3>{selected.name} · {selected.note}</h3>{selected.records()}
    </section>}
  </div>;
}
