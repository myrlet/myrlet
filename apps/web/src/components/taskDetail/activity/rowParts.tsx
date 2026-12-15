/** Shared chrome for one Activity timeline row: head, toggle, status/error badges, IO blocks. */

import type { ReactNode } from "react";
import { Copy } from "lucide-react";

const clock = new Intl.DateTimeFormat(undefined, {
  hourCycle: "h23",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
});

export function ActivityTime({ ms }: { ms?: number | null }) {
  if (ms == null) return null;
  const date = new Date(ms);
  if (!Number.isFinite(date.getTime())) return null;
  return (
    <time className="activity-clock tabular" dateTime={date.toISOString()} title={date.toLocaleString()}>
      {clock.format(date)}
    </time>
  );
}

interface RowHeaderProps {
  readonly timestampMs?: number | null;
  readonly seq: number;
  readonly label: string;
  readonly preview: string | null;
  readonly statusLabel: string | null;
  readonly status: string | null;
  readonly errorKind: "harness" | "tool" | null;
  readonly expandable: boolean;
  readonly expanded: boolean;
  readonly bodyId: string;
  readonly kind: string;
  readonly roundNumber?: number | null;
  readonly trailing?: ReactNode;
  readonly onToggle: () => void;
}

export function RowHeader({
  seq,
  timestampMs,
  label,
  preview,
  statusLabel,
  status,
  errorKind,
  expandable,
  expanded,
  bodyId,
  kind,
  roundNumber,
  trailing,
  onToggle,
}: RowHeaderProps) {
  const sequence = `#${String(seq).padStart(3, "0")}`;
  const content = (
    <>
      <span className="log-time" title={sequence}>
        {timestampMs == null ? sequence : <ActivityTime ms={timestampMs} />}
      </span>
      <span className="log-kind" title={label}>
        {kind}
      </span>
      {roundNumber != null && (
        <span className="log-round" title={`Source Round ${roundNumber}`}>
          Round {roundNumber}
        </span>
      )}
      <span className="log-summary" title={preview ?? label}>
        {preview || label}
      </span>
      {trailing}
      {(status === "running" || status === "incomplete") && <span className="log-status">{statusLabel}</span>}
      {errorKind && (
        <span className="visually-hidden">
          {errorKind === "harness" ? "Harness error" : "Tool reported error"}
        </span>
      )}
    </>
  );
  return expandable ? (
    <button
      type="button"
      className="activity-toggle log-line"
      aria-expanded={expanded}
      aria-controls={bodyId}
      aria-label={`${sequence} ${label} · ${preview ?? ""} — ${expanded ? "collapse" : "expand"}`}
      onClick={onToggle}
    >
      {content}
    </button>
  ) : (
    <div className="log-line">{content}</div>
  );
}

interface IoBlockProps {
  readonly label: string;
  readonly text: string;
  readonly copyName: string;
  readonly onCopy: () => void;
  readonly onOpenWide?: () => void;
  /** `input` is the call's structured input; `output` is what it returned. */
  readonly tone?: "output" | "input";
}

/** One complete stored value, wrapped for narrow panes and scrollable when tall. */
export function IoBlock({ label, text, copyName, onCopy, onOpenWide, tone = "output" }: IoBlockProps) {
  return (
    <div className="activity-io" data-io={tone}>
      <div className="activity-io-head">
        <span className="activity-io-label">{label}</span>
        <button
          type="button"
          className="button button-sm button-ghost activity-io-copy"
          onClick={onCopy}
          aria-label={`Copy ${copyName}`}
          title={`Copy ${copyName}`}
        >
          <Copy size={11} strokeWidth={1.75} aria-hidden="true" />
          <span>Copy</span>
        </button>
        {onOpenWide === undefined ? null : (
          <button type="button" className="button button-sm button-ghost activity-io-wide" onClick={onOpenWide}>
            Wide view
          </button>
        )}
      </div>
      <pre className="activity-io-value" tabIndex={0}>
        {text}
      </pre>
    </div>
  );
}

/** A compact metadata line such as `running · 1.2s`. */
export function MetaLine({ parts }: { readonly parts: (string | null | undefined)[] }) {
  const shown = parts.filter((part): part is string => part != null && part !== "");
  if (shown.length === 0) return null;
  return <p className="activity-meta-line mono">{shown.join(" · ")}</p>;
}
