import { Button, IconButton } from "../../shared/ui/Button";
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { DropdownMenu, MenuItem } from "../../shared/ui/DropdownMenu";
import { ChevronDown, ChevronLeft, ChevronRight, FileText } from "lucide-react";
import type { RoundDetail, RoundSummary, TaskRecord } from "../../api/types";
import { formatCount, ROUND_END_REASON_LABELS, formatCompactDateTime, formatDuration, formatRoundCounts, formatTimestamp } from "../../format";
import { roundOutcomeLabel, formatRoundTotals } from "../../model/taskRounds";
import type { RoundHistoryState } from "../../state/useRoundHistory";
import { tokenCount } from "../../model/triage";
import { formatTokens } from "./TokenUsage";
import { StepMeter } from "./ExecutionPlan";
import { stepReport } from "./planSegments";

function RoundRow({
  round, maxDuration, maxTokens,
  selected,
  report,
  showSeconds,
  repeatDate,
  highlighted,
  inlineOutcome,
  commonOutcome,
  allResults,
  onSelect,
}: {
  readonly round: RoundSummary;
  readonly maxDuration: number;
  readonly maxTokens: number;
  readonly selected: boolean;
  readonly report: ReturnType<typeof stepReport> | null;
  readonly showSeconds: boolean;
  readonly repeatDate?: boolean;
  readonly highlighted?: boolean;
  readonly inlineOutcome?: string;
  readonly commonOutcome: boolean;
  readonly allResults: boolean;
  readonly onSelect: () => void;
}) {
  const start = formatCompactDateTime(round.startedAtMs);
  const [date, clock] = start.includes(":") && start.includes(" ") ? start.split(" ") : [null, start];
  const time = showSeconds ? clock + formatTimestamp(round.startedAtMs).slice(-3) : clock;
  const outcome = roundOutcomeLabel(round.reason, round.endedAtMs);
  const duration = round.endedAtMs === null ? null : formatDuration(round.startedAtMs, round.endedAtMs);
  const { knownSteps, completedSteps } = report ?? round;
  const tokens = tokenCount(round.usage);
  const usage = tokens == null ? null : `${formatCount(tokens)} reported tokens`;
  const count = formatRoundCounts(knownSteps, completedSteps);
  const steps = knownSteps ? `${count} steps` : "No steps reported";
  const tooltip = report ? `${report.done} completed · ${report.skipped} skipped` : `${steps} · By step count`;
  return (
    <li>
      <button
        type="button"
        className="round-row"
        data-round={round.number}
        data-highlighted={highlighted || undefined}
        title={`Round ${round.number} · ${formatTimestamp(round.startedAtMs)} · ${outcome}`}
        data-open={round.endedAtMs === null || undefined}
        aria-pressed={selected}
        aria-label={`Round ${round.number}, ${outcome}${round.hasResult ? ", result available" : ""}`}
        aria-description={[formatTimestamp(round.startedAtMs), duration, steps, usage].filter(Boolean).join(" · ")}
        onClick={onSelect}
      >
        <span className="round-comparison" aria-hidden="true">
          {round.endedAtMs != null && <i style={{width: `${100 * (round.endedAtMs - round.startedAtMs) / maxDuration}%`}} />}
          {tokens != null && <b style={{width: `${100 * tokens / maxTokens}%`}} />}
        </span>
        <span className="round-row-time tabular" title={formatTimestamp(round.startedAtMs)}>
          {date && <span className="round-row-date" data-repeat={repeatDate || undefined}>{date}</span>}
          <strong>R{round.number}</strong>
          <span>{time}</span>
          {inlineOutcome && <span className="round-row-outcome">{inlineOutcome}</span>}
          {round.hasResult && !allResults && <FileText size={12} aria-label="Result available" />}
          {tokens != null && (
            <span className="round-row-usage" title={usage ?? undefined}>
              {formatTokens(tokens)}<span className="round-token-unit"> tok</span>
            </span>
          )}
        </span>
        {!commonOutcome && (
          <span className="round-row-outcome" title={outcome}>
            {round.endedAtMs !== null && round.reason ? ROUND_END_REASON_LABELS[round.reason] : outcome}
          </span>
        )}
        <span className="round-row-duration tabular">{duration}</span>
        {knownSteps > 0 && (
          <span className="round-row-steps tabular" title={tooltip}>
            <span className="round-completion" aria-hidden>
              {report ? <StepMeter report={report} /> : (
                <span className="round-summary-fill" style={{ transform: `scaleX(${completedSteps / knownSteps})` }} />
              )}
            </span>
            <span>{count}<span className="visually-hidden"> steps</span></span>
          </span>
        )}
      </button>
    </li>
  );
}

export function RoundList({ task, history, active, selectedNumber, selectedDetail, select, selectAll }: {
  task: TaskRecord;
  history: RoundHistoryState;
  active: boolean;
  selectedNumber: number;
  selectedDetail?: RoundDetail | null;
  select: (number: number) => void;
  selectAll?: () => void;
}) {
  const { id: taskId, rounds: stats } = task;
  const latest = stats.current ?? stats.observed;
  const { rounds: summaries, loading, loadingMore, error, hasMore, loadMore, retry, awaitingFirstPage } = history;
  // Use one snapshot for the selected outcome, counts and segments. All other
  // rows have summaries only, so never infer their step order or estimates.
  const detail = active && selectedDetail?.taskId === taskId && selectedDetail.number === selectedNumber
    ? selectedDetail : null;
  const report = detail && stepReport(detail.progress, task.kind === "execution" ? task.status : "finished", detail.endedAtMs === null);
  const rounds = detail ? summaries.map(round => round.number === selectedNumber ? detail : round) : summaries;
  // A live tail must never inherit the settled rows' shared outcome.
  const maxDuration = Math.max(1, ...rounds.map(r => (r.endedAtMs ?? r.startedAtMs) - r.startedAtMs));
  const maxTokens = Math.max(1, ...rounds.map(r => tokenCount(r.usage) ?? 0));
  const settled = rounds.filter(round => round.endedAtMs !== null);
  const complete = !hasMore && rounds.length === stats.observed && settled.length === stats.settled &&
    rounds.every(round => (round.endedAtMs === null) === (round.number === stats.current));
  const commonReason = complete && rounds.length > 1 && stats.current == null &&
    rounds.every(round => round.reason === rounds[0].reason) ? rounds[0].reason : null;
  const idleCount = settled.filter(round => round.reason === "idle").length;
  const repeatedIdle = complete && idleCount > 1 && idleCount > settled.length / 2;
  const only = !hasMore && rounds.length === 1 && stats.observed === 1 ? rounds[0] : null;
  const sharedResults = complete && settled.length > 1 && settled.every(round => round.hasResult);
  const resultLabel = stats.current == null ? "All rounds have results" : "All settled rounds have results";
  const singleOutcome = only && only.reason !== task.status
    ? only.reason ? ROUND_END_REASON_LABELS[only.reason] : roundOutcomeLabel(null, only.endedAtMs)
    : undefined;
  const reason = commonReason && ROUND_END_REASON_LABELS[commonReason];
  const pending = loading || (rounds.length === 0 && awaitingFirstPage);
  const list = useRef<HTMLElement>(null);
  // Link a hovered or focused fact to its source without switching the reader,
  // moving the list, or mounting a listener for every Activity row.
  const [highlighted, setHighlighted] = useState<number>();
  const canHighlight = !active && stats.observed > 1;
  useEffect(() => {
    const split = list.current?.closest<HTMLElement>(".bench-split");
    if (!canHighlight || !split) return;
    function identify(event: Event) {
      const source = event.target instanceof Element && event.target.closest<HTMLElement>("[data-source-round]");
      setHighlighted(source ? Number(source.dataset.sourceRound) : undefined);
    }
    const clear = () => setHighlighted(undefined);
    split.addEventListener("pointerover", identify);
    split.addEventListener("pointerleave", clear);
    split.addEventListener("focusin", identify);
    split.addEventListener("focusout", clear);
    return () => {
      split.removeEventListener("pointerover", identify);
      split.removeEventListener("pointerleave", clear);
      split.removeEventListener("focusin", identify);
      split.removeEventListener("focusout", clear);
      clear();
    };
  }, [canHighlight, taskId]);
  const selectedLoaded = rounds.some(round => round.number === selectedNumber);
  const sourceBeyondPage = canHighlight && hasMore && highlighted != null && highlighted <= stats.observed &&
    !rounds.some(round => round.number === highlighted);
  const outcomeHint = reason || (repeatedIdle ? `${idleCount} Idle` : null);
  const totals = reason ? `${stats.settled} · ${reason}` : `${formatRoundTotals(stats)} settled`;
  // Round detail already contains its authoritative summary. Keep it visible
  // beyond the page boundary without walking every intervening cursor.
  const outside = hasMore && !selectedLoaded ? detail : null;
  const remaining = stats.observed - rounds.length - (outside ? 1 : 0);
  const focusWhenReady = useRef<number | null>(null);
  const pageRequest = useRef<{ count: number; button: HTMLButtonElement } | null>(null);
  function moveTo(number: number, focusRow: boolean) {
    const pane = list.current;
    if (pane && focusRow) {
      const row = pane.querySelector<HTMLButtonElement>(`.round-row[data-round="${number}"]`);
      const fallback = number === 1 ? ".round-nav button:last-child" : ".round-nav button:first-child";
      focusWhenReady.current = row ? null : number;
      (row ?? pane.querySelector<HTMLButtonElement>(fallback))?.focus({ preventScroll: true });
    }
    select(number);
  }
  function navigate(event: KeyboardEvent<HTMLElement>) {
    if (event.metaKey || event.altKey || event.ctrlKey || event.shiftKey || event.nativeEvent.isComposing) return;
    const button = event.target as HTMLElement;
    if (button.matches(".round-more") && ["ArrowUp", "ArrowDown"].includes(event.key)) {
      event.preventDefault();
      const neighbor = event.key === "ArrowUp" ? rounds.at(-1) : outside;
      if (neighbor) moveTo(neighbor.number, true);
      return;
    }
    if (!button.matches(".round-row, .round-nav button")) return;
    const current = Number(button.dataset.round ?? selectedNumber);
    const next = {
      ArrowLeft: current - 1, ArrowUp: current - 1,
      ArrowRight: current + 1, ArrowDown: current + 1,
      Home: 1, End: latest,
    }[event.key];
    if (next === undefined) return;
    // The workbench uses these keys to change Tasks outside the Round list.
    event.preventDefault();
    if (next >= 1 && next <= latest) moveTo(next, true);
  }
  // Keep keyboard paging at the first new row. Reflow can also change the
  // direction of the list, so reveal the selection on either axis.
  useLayoutEffect(() => {
    const pane = list.current;
    if (!pane) return;
    const selected = pane.querySelector<HTMLButtonElement>('[aria-pressed="true"]');
    const request = pageRequest.current;
    const appended = request && rounds.length > request.count;
    const stillPaging = request && (document.activeElement === request.button ||
      (!request.button.isConnected && document.activeElement === document.body));
    if (appended || error || !stillPaging) pageRequest.current = null;
    const newlyLoaded = appended && stillPaging
      ? pane.querySelectorAll<HTMLButtonElement>(".round-list .round-row")[request.count] : null;
    // Do not pull the list back to the selected item after the operator moved
    // to another row while the page request was in flight.
    if (appended && !stillPaging) return;
    const target = newlyLoaded ?? selected;
    if (!target) return;
    if (newlyLoaded || (focusWhenReady.current === selectedNumber && pane.contains(document.activeElement))) {
      target.focus({ preventScroll: true });
      focusWhenReady.current = null;
    }
    const reveal = () => {
      if (!target.isConnected) return;
      const bounds = target.getBoundingClientRect();
      const strip = target.closest("ul");
      if (strip && strip.scrollWidth > strip.clientWidth) {
        const viewport = strip.getBoundingClientRect();
        if (bounds.left < viewport.left) strip.scrollLeft += bounds.left - viewport.left;
        else if (bounds.right > viewport.right) strip.scrollLeft += bounds.right - viewport.right;
      }
      const head = pane.querySelector("header")?.getBoundingClientRect();
      const bottom = bounds.bottom - pane.getBoundingClientRect().bottom;
      if (head && bounds.top < head.bottom) pane.scrollTop += bounds.top - head.bottom;
      else if (bottom > 0) pane.scrollTop += bottom;
    };
    reveal();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(reveal);
    observer.observe(pane);
    return () => observer.disconnect();
  }, [active, selectedNumber, selectedLoaded, !!outside, rounds.length, error]);

  return (
    <section ref={list} className="round-history-list" aria-label="Round history" onKeyDown={navigate}
      data-common={commonReason || repeatedIdle || undefined} data-single={only ? true : undefined}>
      {selectAll && <>
        <button type="button" className="round-all" aria-pressed={!active} onClick={selectAll}>All rounds</button>
        <DropdownMenu label="Choose round" align="start" className="activity-overflow-menu"
          trigger={<button type="button" className="round-picker">{active ? `Round ${selectedNumber}` : "All rounds"}<ChevronDown size={14} aria-hidden /></button>}>
          <MenuItem className="activity-overflow-item" onClick={selectAll}>All rounds</MenuItem>
          {[...rounds, ...(outside ? [outside] : [])].map(r => (
            <MenuItem className="activity-overflow-item" key={r.number} onClick={() => select(r.number)}>
              Round {r.number} · {roundOutcomeLabel(r.reason, r.endedAtMs)}
            </MenuItem>
          ))}
          {hasMore && <MenuItem className="activity-overflow-item" disabled={loadingMore} closeOnClick={false}
            onClick={() => void loadMore()}>{loadingMore ? "Loading…" : "Load more rounds"}</MenuItem>}
        </DropdownMenu>
      </>}
      {stats.observed > 1 && <header className="round-history-head">
        <span className="round-history-title">Rounds</span>
        <span className="round-history-count tabular" title={[`${formatRoundTotals(stats)} settled`, outcomeHint].filter(Boolean).join(" · ")}>
          {sourceBeyondPage ? `Source · ${highlighted}` : totals}
        </span>
        {sharedResults && (
          <span className="round-all-results" title={resultLabel}>
            <FileText size={13} aria-label={resultLabel} />
          </span>
        )}
        {latest > 1 && (
          <div className="round-nav">
            <IconButton label="Previous round" title="Previous round"
              disabled={selectedNumber <= 1} onClick={() => moveTo(selectedNumber - 1, selectedNumber === 2)}>
              <ChevronLeft size={16} aria-hidden />
            </IconButton>
            <IconButton label="Next round" title="Next round"
              disabled={selectedNumber >= latest} onClick={() => moveTo(selectedNumber + 1, selectedNumber + 1 === latest)}>
              <ChevronRight size={16} aria-hidden />
            </IconButton>
          </div>
        )}
      </header>}
      {error !== null ? (
        <div className="alert alert-error" role="alert">
          <span>{error}</span>
          <Button size="sm" onClick={() => void retry()}>
            Retry
          </Button>
        </div>
      ) : null}
      {rounds.length === 0 ? (
        !error && (
          <p className="reading-empty" role="status">
            {pending ? "Loading Rounds…" : "Round list unavailable."}
          </p>
        )
      ) : (
        <ul className="round-list" aria-label="Rounds">
          {rounds.map((round, index) => (
            <RoundRow
              key={round.number}
              round={round} maxDuration={maxDuration} maxTokens={maxTokens}
              inlineOutcome={singleOutcome}
              highlighted={canHighlight && highlighted === round.number}
              repeatDate={index > 0 && formatTimestamp(rounds[index - 1].startedAtMs).slice(0, 10) ===
                formatTimestamp(round.startedAtMs).slice(0, 10)}
              report={round === detail ? report : null}
              commonOutcome={commonReason !== null || only !== null || (repeatedIdle && round.reason === "idle")}
              allResults={sharedResults && round.endedAtMs !== null}
              showSeconds={[rounds[index - 1], rounds[index + 1]].some(other =>
                other && Math.floor(other.startedAtMs / 60000) === Math.floor(round.startedAtMs / 60000))}
              selected={active && round.number === selectedNumber}
              onSelect={() => select(round.number)}
            />
          ))}
          {hasMore && (
            <li className="round-page">
              <Button size="sm" className="round-more"
                aria-busy={loadingMore || undefined} aria-disabled={loadingMore || undefined}
                onClick={event => {
                  if (loadingMore) return;
                  pageRequest.current = { count: rounds.length, button: event.currentTarget };
                  void loadMore();
                }}>
                {loadingMore ? "Loading…" : remaining > 0 ? `Load more (${remaining} left)` : "Load more"}
              </Button>
            </li>
          )}
          {outside && (
            <RoundRow key={outside.number} round={outside} maxDuration={maxDuration} maxTokens={maxTokens} selected report={report}
              commonOutcome={false} allResults={false} showSeconds={false}
              onSelect={() => select(outside.number)} />
          )}
        </ul>
      )}
    </section>
  );
}
