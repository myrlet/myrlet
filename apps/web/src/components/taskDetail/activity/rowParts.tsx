/** Shared chrome for one Activity timeline row: head, toggle, status/error badges, IO blocks. */

import { Button } from "../../../shared/ui/Button";
import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  Bell, Brain, Check, ChevronRight, CircleAlert, CircleDashed, Copy, FileOutput, Layers, ListMinus,
  MessageSquare, Milestone, Terminal, Search, File, Wrench, type LucideIcon,
} from "lucide-react";
import type { ActivityKind } from "../../../api/types";
import { formatDurationMs } from "../../../format";
import {
  activityDisplayTime,
  activityTimeSourceLabel,
} from "../activityFacts";

const icons: Record<ActivityKind, LucideIcon> = {
  lifecycle: Milestone,
  message: MessageSquare,
  reasoning: Brain,
  toolCall: Wrench,
  backgroundTask: Layers,
  notification: Bell,
  error: CircleAlert,
  unknown: CircleDashed,
  output: FileOutput,
  omitted: ListMinus,
};

// A collapsed preview can use a field's shape without interpreting native tool names.
function inputIcon(input: unknown) {
  if (!input || typeof input !== "object") return null;
  const fields = input as Record<string, unknown>;
  if (typeof fields.command === "string" || typeof fields.cmd === "string") return Terminal;
  if (typeof fields.query === "string" || typeof fields.pattern === "string") return Search;
  if (typeof fields.file_path === "string" || typeof fields.path === "string") return File;
  return null;
}

export function ActivityIcon({ kind, label, glyph }: { kind: ActivityKind; label: string; glyph?: LucideIcon | null }) {
  const Icon = glyph ?? icons[kind];
  return (
    <span className="log-kind" title={label}>
      <Icon size={15} strokeWidth={1.7} aria-hidden />
      <span className="visually-hidden">{label}</span>
    </span>
  );
}

const clock = new Intl.DateTimeFormat(undefined, {
  hourCycle: "h23",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
});

function ActivityTime({
  ms,
  source,
  timeSource,
}: {
  ms?: number | null;
  source?: string;
  timeSource?: "source" | "receipt";
}) {
  if (ms == null) return null;
  const date = new Date(ms);
  if (!Number.isFinite(date.getTime())) return null;
  const timeLabel = timeSource ? activityTimeSourceLabel(timeSource) : null;
  const readable = [clock.format(date), timeLabel, source].filter(Boolean).join(" · ");
  return (
    <time
      className="activity-clock tabular"
      dateTime={date.toISOString()}
      title={[date.toLocaleString(), timeLabel, source].filter(Boolean).join(" · ")}
      aria-label={readable}
      data-time-source={timeSource}
    >
      {clock.format(date)}
    </time>
  );
}

export function ActivityStamp({
  timestampMs,
  receivedAtMs,
  seq,
  round,
}: {
  timestampMs?: number | null;
  receivedAtMs?: number | null;
  seq: number;
  round?: number | null;
}) {
  const sequence = `#${String(seq).padStart(3, "0")}`;
  const source = round == null ? sequence : `${sequence} · Round ${round}`;
  const time = activityDisplayTime({ timestampMs, receivedAtMs });
  const timeSource = time?.source ?? "sequence";
  const title = `${activityTimeSourceLabel(time?.source ?? null)} · ${source}`;
  return (
    <span className="log-time" title={title} data-time-source={timeSource}>
      {time && <span aria-hidden="true">{time.source === "source" ? "Native" : "Hub"} </span>}
      {time == null ? sequence : <ActivityTime ms={time.ms} source={source} timeSource={time.source} />}
      {round != null && <span className="visually-hidden">Round {round}</span>}
    </span>
  );
}

/** A reported duration as a slim shared-scale bar plus its exact number. */
export function ActivityDuration({
  ms,
  referenceMs,
}: {
  readonly ms: number | null;
  readonly referenceMs?: number;
}) {
  const label = formatDurationMs(ms);
  if (label == null) return null;
  const percent = ms != null && referenceMs != null && referenceMs > 0
    ? Math.max(0, Math.min(100, ms / referenceMs * 100))
    : 0;
  return (
    <span className="activity-trailing-group mono tabular" data-instant={ms === 0 || undefined}>
      <span className="activity-duration-track" aria-hidden="true">
        <i style={{ width: `${percent}%` }} />
      </span>
      <span className="activity-duration-badge">{label}</span>
    </span>
  );
}

interface RowHeaderProps {
  readonly timestampMs?: number | null;
  readonly receivedAtMs?: number | null;
  readonly seq: number;
  readonly label: string;
  readonly preview: string | null;
  readonly statusLabel: string | null;
  readonly status: string | null;
  readonly errorKind: "harness" | "tool" | "background" | null;
  readonly durationLabel?: string | null;
  readonly expandable: boolean;
  readonly expanded: boolean;
  readonly bodyId: string;
  readonly kind: ActivityKind;
  readonly input?: unknown;
  readonly roundNumber?: number | null;
  readonly trailing?: ReactNode;
  readonly onToggle: () => void;
}

export function RowHeader({
  seq,
  timestampMs,
  receivedAtMs,
  label,
  preview,
  statusLabel,
  status,
  errorKind,
  durationLabel,
  expandable,
  expanded,
  bodyId,
  kind,
  roundNumber,
  input,
  trailing,
  onToggle,
}: RowHeaderProps) {
  const sequence = `#${String(seq).padStart(3, "0")}`;
  const error =
    errorKind === "tool"
      ? "Tool reported error"
      : errorKind === "harness"
        ? "Harness error"
        : errorKind === "background"
          ? "Background task reported failure"
          : null;
  const glyph = !error && kind === "toolCall" ? inputIcon(input) : null;
  const compactCommand = glyph === Terminal && !!preview;
  const content = (
    <>
      <ActivityStamp
        timestampMs={timestampMs}
        receivedAtMs={receivedAtMs}
        seq={seq}
        round={roundNumber}
      />
      <ActivityIcon kind={errorKind ? "error" : kind} label={error ?? label} glyph={glyph} />
      {kind === "toolCall" && preview && !compactCommand && <span className="log-tool" title={label}>{label}</span>}
      <span className="log-summary" title={preview ?? label}>
        {preview || label}
      </span>
      {compactCommand && <span className="log-command-name" title={label}>{label}</span>}
      {trailing}
      {(status === "running" || status === "incomplete") && <span className="log-status">{statusLabel}</span>}
      {expandable && <ChevronRight size={13} className="log-chevron" aria-hidden />}
    </>
  );
  return expandable ? (
    <button
      type="button"
      className="activity-toggle log-line"
      aria-expanded={expanded}
      aria-controls={bodyId}
      aria-description={activityTimeSourceLabel(activityDisplayTime({ timestampMs, receivedAtMs })?.source ?? null)}
      aria-label={[sequence, roundNumber != null && `Round ${roundNumber}`, error, label, preview, durationLabel, statusLabel, expanded ? "collapse" : "expand"]
        .filter(Boolean).join(" · ")}
      onClick={onToggle}
    >
      {content}
    </button>
  ) : (
    <div className="log-line" tabIndex={roundNumber == null ? undefined : 0}>{content}</div>
  );
}

interface IoBlockProps {
  readonly label: string;
  readonly text: string;
  readonly copyName: string;
  readonly onCopy: () => void;
  readonly onOpenWide?: () => void;
  /** `input` is the call's structured input; `output` is what it returned. */
  readonly previewLines?: number;
  readonly tone?: "output" | "input";
}

/** One complete stored value, wrapped for narrow panes and scrollable when tall. */
export function IoBlock({ label, text, copyName, onCopy, onOpenWide, previewLines, tone = "output" }: IoBlockProps) {
  const [open, setOpen] = useState(false);
  const [copied, setCopied] = useState(false);
  const copyTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => clearTimeout(copyTimer.current), []);
  const lines = previewLines ? text.split(/\r?\n/) : [];
  const remaining = lines.length - (previewLines ?? 0);
  const folded = remaining > 0 && !open;
  return (
    <div className="activity-io" data-io={tone}>
      <div className="activity-io-head">
        <span className="activity-io-label">{label}</span>
        <Button
          size="sm" variant="ghost" className="activity-io-copy"
          onClick={() => {
            onCopy();
            setCopied(true);
            clearTimeout(copyTimer.current);
            copyTimer.current = window.setTimeout(() => setCopied(false), 1400);
          }}
          aria-label={`Copy ${copyName}`}
          title={`Copy ${copyName}`}
        >
          {copied ? <Check size={11} strokeWidth={2} aria-hidden="true" /> : <Copy size={11} strokeWidth={1.75} aria-hidden="true" />}
          <span>{copied ? "Copied" : "Copy"}</span>
        </Button>
        {onOpenWide === undefined ? null : (
          <Button size="sm" variant="ghost" className="activity-io-wide" onClick={onOpenWide}>
            Wide view
          </Button>
        )}
      </div>
      <pre className="activity-io-value" tabIndex={0}>
        {folded ? lines.slice(0, previewLines).join("\n") : text}
      </pre>
      {remaining > 0 && (
        <button type="button" className="activity-io-more" aria-expanded={open} onClick={() => setOpen(!open)}>
          {folded ? `Show ${remaining} more ${remaining === 1 ? "line" : "lines"}` : "Show less"}
        </button>
      )}
    </div>
  );
}

/** A compact metadata line such as `running · 1.2s`. */
export function MetaLine({ parts }: { readonly parts: (string | null | undefined)[] }) {
  const shown = parts.filter((part): part is string => part != null && part !== "");
  if (shown.length === 0) return null;
  return <p className="activity-meta-line mono">{shown.join(" · ")}</p>;
}
