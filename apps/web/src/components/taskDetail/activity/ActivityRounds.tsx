import { ChevronRight } from "lucide-react";
import { useMemo, useRef, type ReactNode } from "react";
import type { ActivityItem, RoundSummary } from "../../../api/types";
import { formatCompactDateTime, formatDuration, formatTimestamp, ROUND_END_REASON_LABELS } from "../../../format";
import { markdownParagraphs } from "../../../model/triage";
import { reportedError } from "../activityFacts";

interface Section {
  first: ActivityItem;
  lastSeq: number;
  rows: TimelineEntry[];
  count: number;
  errors: number;
  message?: string;
}

export type TimelineEntry =
  | { readonly kind: "single"; readonly item: ActivityItem }
  | { readonly kind: "reasoningGroup" | "turnBoundary" | "read" | "shell"; readonly items: ActivityItem[] };

/** Split only adjacent sources. A late event stays in sequence, even if its Round appeared earlier. */
function sectionsOf(entries: readonly TimelineEntry[]) {
  const sections: Section[] = [];
  for (const entry of entries) {
    const first = entry.kind === "single" ? entry.item : entry.items[0];
    let section = sections.at(-1);
    if (!section || (section.first.roundNumber ?? null) !== (first.roundNumber ?? null)) {
      section = { first, lastSeq: first.seq, rows: [], count: 0, errors: 0 };
      sections.push(section);
    }
    section.lastSeq = entry.kind === "single" ? first.seq : entry.items[entry.items.length - 1].seq;
    section.rows.push(entry);
    section.count += entry.kind === "single" ? 1 : entry.items.length;
    if (reportedError(first)) section.errors++;
    if (first.kind === "message" && first.data.role === "assistant" && first.data.text.trim()) {
      section.message = first.data.text;
    }
  }
  return sections;
}

export function ActivityRounds({ entries, rounds, latest, filtered, openBySeq, onToggleRound, toggleSection, children }: {
  entries: readonly TimelineEntry[];
  rounds: readonly RoundSummary[];
  latest: number | null;
  filtered: boolean;
  openBySeq: ReadonlyMap<number, boolean>;
  onToggleRound: (firstSeq: number, open: boolean) => void;
  toggleSection: (summary: HTMLElement, commit?: () => void) => void;
  children: (entry: TimelineEntry) => ReactNode;
}) {
  const sections = useMemo(() => sectionsOf(entries), [entries]);
  const history = useMemo(() => new Map(rounds.map(round => [round.number, round])), [rounds]);
  const seenLiveOpen = useRef(new Set<number>());
  if (latest == null || (sections.length === 1 && (latest <= 1 || sections[0].first.roundNumber == null))) {
    return entries.map(children);
  }
  return sections.map(({ first, lastSeq, rows, count, errors, message }, index) => {
    const edges = { "data-first-seq": first.seq, "data-last-seq": lastSeq };
    const number = first.roundNumber;
    if (number == null) {
      return <li key={first.seq} {...edges} className="activity-unattributed">
        <span>Unknown source</span>
        <ul className="activity-round-events">{rows.map(children)}</ul>
      </li>;
    }
    const round = history.get(number);
    const time = round?.startedAtMs;
    const previous = sections[index - 1]?.first;
    const prevTime = previous?.roundNumber == null ? null : history.get(previous.roundNumber)?.startedAtMs;
    const next = sections[index + 1]?.first.roundNumber;
    const nextTime = next == null ? null : history.get(next)?.startedAtMs;
    const showSeconds = time != null && [prevTime, nextTime].some(other =>
      other != null && Math.floor(time / 60000) === Math.floor(other / 60000));
    const stamp = time == null ? `#${first.seq}` : formatCompactDateTime(time, showSeconds ? "second" : "minute");
    const label = time != null && prevTime != null && formatTimestamp(time).slice(0, 10) === formatTimestamp(prevTime).slice(0, 10)
      ? stamp.split(" ").at(-1) : stamp;
    const duration = round?.endedAtMs == null ? null : formatDuration(round.startedAtMs, round.endedAtMs);
    const outcome = round?.reason && round.reason !== "idle" ? ROUND_END_REASON_LABELS[round.reason] : null;
    const scopeWord = filtered ? "matched" : "loaded";
    const description = [
      `Round ${number}`, round ? formatTimestamp(round.startedAtMs) : `Event #${first.seq}`,
      duration, outcome, `${count} ${scopeWord} ${count === 1 ? "event" : "events"}`,
      errors && `${errors} ${errors === 1 ? "error" : "errors"}`,
    ].filter(Boolean).join(" · ");
    if (!filtered && !openBySeq.has(first.seq) && number >= latest) {
      seenLiveOpen.current.add(first.seq);
    }
    const open = filtered || (openBySeq.get(first.seq) ?? (number >= latest || seenLiveOpen.current.has(first.seq)));
    const preview = message && markdownParagraphs(message)[0];
    const eventSummary = `${count} ${scopeWord}`;
    const errorSummary = errors ? `${errors} ${errors === 1 ? "error" : "errors"}` : null;
    return <li key={`${filtered}-${first.seq}`} {...edges} data-source-round={number}>
      <details
        className="activity-round"
        open={open}
        onToggle={event => {
          const nextOpen = event.currentTarget.open;
          if (!filtered && nextOpen !== open) onToggleRound(first.seq, nextOpen);
        }}
      >
        <summary title={description} aria-label={description} aria-description={preview} onClick={event => {
          event.preventDefault();
          toggleSection(event.currentTarget, () => onToggleRound(first.seq, !open));
        }}>
          <ChevronRight size={13} aria-hidden />
          <span className="activity-round-time tabular">R{number} · {label}</span>
          <span className="activity-round-preview truncate">{preview}</span>
          <span className="activity-round-count tabular">{eventSummary}</span>
          {errorSummary && <span className="activity-round-errors">{errorSummary}</span>}
          {outcome && <span>{outcome}</span>}
          {duration && <span className="tabular">{duration}</span>}
        </summary>
        <ul className="activity-round-events">{rows.map(children)}</ul>
      </details>
    </li>;
  });
}
