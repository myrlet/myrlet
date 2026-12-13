/** Shared chrome for one Activity timeline row: head, toggle, status/error badges, IO blocks. */

import type { ReactNode } from "react";
import { ChevronRight, Copy } from "lucide-react";

const clock = new Intl.DateTimeFormat(undefined, { hourCycle: "h23", hour: "2-digit", minute: "2-digit", second: "2-digit" });

export function ActivityTime({ ms }: { ms?: number | null }) {
  if (ms == null) return null;
  const date = new Date(ms);
  if (!Number.isFinite(date.getTime())) return null;
  return <time className="activity-clock tabular" dateTime={date.toISOString()} title={date.toLocaleString()}>{clock.format(date)}</time>;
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
  readonly icon: ReactNode;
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
  icon,
  trailing,
  onToggle,
}: RowHeaderProps) {
  const showStatus =
    statusLabel !== null && (status === "running" || status === "incomplete");
  const handleHeadClick = (event: React.MouseEvent<HTMLDivElement>): void => {
    if (!expandable) return;
    const target = event.target;
    if (target instanceof Element && target.closest("button, a")) {
      return;
    }
    onToggle();
  };

  return (
    <div
      className="activity-row-head"
      data-expandable={expandable ? "true" : undefined}
      onClick={handleHeadClick}
    >
      {icon}
      <span className="activity-seq mono tabular" title={`Sequence ${seq}`}>
        #{String(seq).padStart(3, "0")}
      </span>
      {expandable ? (
        <button
          type="button"
          className="activity-toggle"
          aria-expanded={expanded}
          aria-controls={bodyId}
          onClick={onToggle}
          title={expanded ? "Collapse this item" : "Expand this item"}
        >
          <ChevronRight size={12} aria-hidden="true" className="activity-chevron" />
          <span className="activity-kind">{label}</span>
          {!expanded && preview !== null ? (
            <span className="activity-row-preview" title={preview}>
              {preview}
            </span>
          ) : null}
          <span className="visually-hidden">
            {expanded ? " — collapse" : " — expand"}
          </span>
        </button>
      ) : (
        <span className="activity-toggle-static">
          <span className="activity-chevron-spacer" aria-hidden="true" />
          <span className="activity-kind">{label}</span>
          {preview !== null ? (
            <span className="activity-row-preview" title={preview}>
              {preview}
            </span>
          ) : null}
        </span>
      )}
      {trailing ?? null}
      {showStatus ? (
        <span className="activity-status" data-status={status ?? undefined}>
          {statusLabel}
        </span>
      ) : null}
      {errorKind !== null ? (
        <span
          className="activity-status"
          data-status={errorKind === "harness" ? "error" : "tool-error"}
          title="Reported by the Harness; Activity is not a Task verdict."
        >
          {errorKind === "harness" ? "Harness error" : "Tool reported error"}
        </span>
      ) : null}
      <ActivityTime ms={timestampMs} />
    </div>
  );
}

interface IoBlockProps {
  readonly label: string;
  readonly text: string;
  readonly copyName: string;
  readonly onCopy: () => void;
  readonly onOpenWide?: () => void;
  /** `command` is the invocation; `output` is what it printed. */
  readonly tone?: "command" | "output" | "input";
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
          <button
            type="button"
            className="button button-sm button-ghost activity-io-wide"
            onClick={onOpenWide}
          >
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

/** A compact metadata line such as `exit 0 · 1.2s`. */
export function MetaLine({ parts }: { readonly parts: (string | null | undefined)[] }) {
  const shown = parts.filter((part): part is string => part != null && part !== "");
  if (shown.length === 0) return null;
  return <p className="activity-meta-line mono">{shown.join(" · ")}</p>;
}
