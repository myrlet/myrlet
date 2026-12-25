import { ChevronRight, Clock3, Copy, CornerDownRight, FileText, Terminal } from "lucide-react";
import { useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import type { HubClient } from "../../../api/client";
import type { ActivityItem, RoundSummary, TaskRecord } from "../../../api/types";
import { formatCompactDateTime, formatDuration, formatTimestamp, ROUND_END_REASON_LABELS } from "../../../format";
import { markdownParagraphs, tokenCount } from "../../../model/triage";
import { useRoundDetail } from "../../../state/useRoundHistory";
import { Button } from "../../../shared/ui/Button";
import { PlanSection } from "../ExecutionPlan";
import { MarkdownText } from "../MarkdownText";
import { formatTokens } from "../TokenUsage";
import { reportedError } from "../activityFacts";

function RoundInlineSummary({
  task,
  roundNumber,
  clientRef,
  onCopyText,
}: {
  readonly task: TaskRecord;
  readonly roundNumber: number;
  readonly clientRef: RefObject<HubClient | null>;
  readonly onCopyText: (label: string, text: string) => void;
}) {
  const read = useRoundDetail({
    taskId: task.id,
    number: roundNumber,
    clientRef,
    active: true,
    revision: task.updatedAtMs,
  });
  const { detail, error, loading } = read;
  if (error) {
    return (
      <div className="activity-round-summary-panel" role="alert">
        <span>{error}</span>
        <Button size="sm" disabled={loading} onClick={() => read.retry()}>Retry</Button>
      </div>
    );
  }
  if (!detail) {
    return <p className="activity-round-summary-panel text-muted" role="status">Loading Round {roundNumber} summary…</p>;
  }
  const result = detail.result?.trim() ? detail.result : null;
  const open = detail.endedAtMs === null;
  return (
    <div className="activity-round-summary-panel" aria-label={`Round ${roundNumber} summary`}>
      {detail.progress && detail.progress.length > 0 && (
        <PlanSection
          steps={detail.progress}
          status={task.kind === "execution" ? task.status : "finished"}
          roundNumber={detail.number}
          live={open}
        />
      )}
      {result ? (
        <div className="activity-round-summary-result">
          <div className="activity-round-summary-head">
            <span>Result</span>
            <button type="button" className="bench-copy" onClick={() => onCopyText(`Round ${detail.number} result`, result)}>
              <Copy size={12} aria-hidden /> Copy
            </button>
          </div>
          <MarkdownText onCopyText={onCopyText} markdown={result} />
        </div>
      ) : (
        <p className="text-muted" role="status">{open ? "No result yet." : "No result captured for this round."}</p>
      )}
    </div>
  );
}

interface Section {
  first: ActivityItem;
  lastSeq: number;
  rows: TimelineEntry[];
  count: number;
  errors: number;
  shellCount: number;
  readCount: number;
  trigger?: string;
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
      section = { first, lastSeq: first.seq, rows: [], count: 0, errors: 0, shellCount: 0, readCount: 0 };
      sections.push(section);
    }
    section.lastSeq = entry.kind === "single" ? first.seq : entry.items[entry.items.length - 1].seq;
    section.rows.push(entry);
    section.count += entry.kind === "single" ? 1 : entry.items.length;
    if (entry.kind === "shell") section.shellCount += entry.items.length;
    else if (entry.kind === "read") section.readCount += entry.items.length;
    else if (entry.kind === "single" && first.kind === "toolCall") {
      const name = first.data.name.toLowerCase();
      if (/bash|shell|exec|run|cmd/.test(name)) section.shellCount += 1;
      else if (/read|view|cat|grep|find|search|glob/.test(name)) section.readCount += 1;
    }
    if (reportedError(first)) section.errors++;
    if (first.kind === "message" && first.data.role === "user" && !section.trigger && first.data.text.trim()) {
      section.trigger = first.data.text;
    }
    if (first.kind === "message" && first.data.role === "assistant" && first.data.text.trim()) {
      section.message = first.data.text;
    }
  }
  return sections;
}

export function ActivityRounds({ entries, rounds, task, clientRef, onCopyText, latest, filtered, openBySeq, onToggleRound, toggleSection, children }: {
  entries: readonly TimelineEntry[];
  rounds: readonly RoundSummary[];
  task?: TaskRecord;
  clientRef?: RefObject<HubClient | null>;
  onCopyText?: (label: string, text: string) => void;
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
  const [openSummaries, setOpenSummaries] = useState<ReadonlySet<number>>(() => new Set());
  if (latest == null || (sections.length === 1 && (latest <= 1 || sections[0].first.roundNumber == null))) {
    return entries.map(children);
  }
  return sections.map(({ first, lastSeq, rows, count, errors, shellCount, readCount, trigger, message }, index) => {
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
    const open = openBySeq.get(first.seq) ?? (filtered || number >= latest || seenLiveOpen.current.has(first.seq));
    const triggerLine = trigger && markdownParagraphs(trigger)[0];
    const preview = message && markdownParagraphs(message)[0];
    const tokens = round ? tokenCount(round.usage) : null;
    const usage = round?.usage;
    const tokIn = usage?.inputTokens ?? 0;
    const tokCache = (usage?.cacheReadTokens ?? 0) + (usage?.cacheWriteTokens ?? 0);
    const tokOut = usage?.outputTokens ?? 0;
    const tokTotal = tokIn + tokCache + tokOut;
    const tokTitle = tokTotal > 0
      ? `Input ${formatTokens(tokIn)} · Cache ${formatTokens(tokCache)} · Output ${formatTokens(tokOut)}`
      : undefined;
    const errorSummary = errors ? `${errors} ${errors === 1 ? "error" : "errors"}` : null;
    const isRunning = round?.endedAtMs === null;
    const knownSteps = round?.knownSteps ?? 0;
    const completedSteps = round?.completedSteps ?? 0;
    const segCount = Math.min(knownSteps, 8);
    const segDone = knownSteps > 0 ? Math.round((completedSteps / knownSteps) * segCount) : 0;
    const canShowSummary = Boolean(task && clientRef?.current && onCopyText && (round?.hasResult || knownSteps > 0));
    const summaryOpen = openSummaries.has(number);
    return <li key={`${filtered}-${first.seq}`} {...edges} data-source-round={number}>
      <article
        className="activity-round-turn"
        data-open={isRunning || undefined}
        data-has-errors={errors > 0 || undefined}
      >
        <header className="activity-round-head" title={description}>
          <div className="activity-round-top">
            <span className="activity-round-dot" aria-hidden />
            <span className="activity-round-time tabular">Round {number}</span>
            <span className="activity-round-stamp tabular">{label}</span>
            <span className="activity-round-metrics tabular">
              {knownSteps > 0 && (
                <span className="activity-round-step-meter" title={`${completedSteps}/${knownSteps} steps completed`}>
                  <span className="activity-round-step-segs" aria-hidden>
                    {Array.from({ length: segCount }, (_, i) => (
                      <i key={i} data-done={i < segDone || undefined} />
                    ))}
                  </span>
                  <span>{completedSteps}/{knownSteps}</span>
                </span>
              )}
              {tokens != null && (
                <span className="activity-round-tok-meter" title={tokTitle}>
                  {tokTotal > 0 && (
                    <span className="activity-round-tok-bar" aria-hidden>
                      {tokIn > 0 && <i style={{ width: `${Math.max(6, (tokIn / tokTotal) * 100)}%`, background: "var(--usage-input)" }} />}
                      {tokCache > 0 && <i style={{ width: `${Math.max(6, (tokCache / tokTotal) * 100)}%`, background: "var(--usage-cache-read)" }} />}
                      {tokOut > 0 && <i style={{ width: `${Math.max(6, (tokOut / tokTotal) * 100)}%`, background: "var(--usage-output)" }} />}
                    </span>
                  )}
                  <span>{formatTokens(tokens)}</span>
                </span>
              )}
              {outcome && <span>{outcome}</span>}
              {duration && (
                <span className="activity-round-dur-chip">
                  <Clock3 size={11} aria-hidden />
                  <span>{duration}</span>
                </span>
              )}
            </span>
          </div>
          {triggerLine && (
            <p className="activity-round-trigger" title={triggerLine}>
              <CornerDownRight size={12} aria-hidden />
              <span>{triggerLine}</span>
            </p>
          )}
          {preview && (
            <p className="activity-round-outcome">
              {preview}
              {canShowSummary && (
                <button
                  type="button"
                  className="activity-round-more-link"
                  aria-expanded={summaryOpen}
                  onClick={() => {
                    setOpenSummaries(current => {
                      const next = new Set(current);
                      if (next.has(number)) next.delete(number);
                      else next.add(number);
                      return next;
                    });
                  }}
                >
                  {summaryOpen ? "Hide full" : "Full result"}
                </button>
              )}
            </p>
          )}
        </header>
        {summaryOpen && task && clientRef && onCopyText && (
          <RoundInlineSummary task={task} roundNumber={number} clientRef={clientRef} onCopyText={onCopyText} />
        )}
        <details
          className="activity-round-trace"
          open={open}
          onToggle={event => {
            const nextOpen = event.currentTarget.open;
            if (nextOpen !== open) onToggleRound(first.seq, nextOpen);
          }}
        >
          <summary
            className="activity-trace-bar"
            aria-label={`Round ${number} execution trace · ${count} events`}
            onClick={event => {
              event.preventDefault();
              toggleSection(event.currentTarget, () => onToggleRound(first.seq, !open));
            }}
          >
            <span className="activity-trace-pill tabular">
              <ChevronRight size={12} className="activity-round-chevron" aria-hidden />
              {shellCount > 0 && <span className="activity-trace-stat" title={`${shellCount} shell commands`}><Terminal size={11} aria-hidden />{shellCount}</span>}
              {readCount > 0 && <span className="activity-trace-stat" title={`${readCount} file reads`}><FileText size={11} aria-hidden />{readCount}</span>}
              <span>{count} {count === 1 ? "event" : "events"}</span>
              {errorSummary && <span className="activity-round-errors">· {errorSummary}</span>}
            </span>
          </summary>
          <ul className="activity-round-events">{rows.map(children)}</ul>
        </details>
      </article>
    </li>;
  });
}
