/**
 * Resizable History dock beside the active canvas.
 *
 * Shared by both layouts. Terminal rows are newest first, with cancelled
 * tasks grouped in their own disclosure. Archive-only spaces start expanded.
 */

import { TaskStatusIcon } from "../StatusBadge";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { IconButton } from "../../shared/ui/Button";
import { WorkerMark } from "../workers/WorkerMark";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { HistoryResize } from "./HistoryResize";
import { ArchiveToggle } from "./ArchiveToggle";
import { isTaskArchived } from "../../model/taskFilters";
import { useDeferredValue, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Archive, ChevronRight, Clock3, History, ListChecks, Search, SearchX, X } from "lucide-react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { CANCEL_STATE_LABELS, formatCompactDateTime, formatCount, taskStateMeta } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { shortId } from "../../model/shortId";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { useTaskCardFacts } from "../../state/TaskCardFacts";

export interface StandaloneHistoryLedgerProps {
  readonly historyOnly?: boolean;
  readonly readingId?: string;
  readonly workers?: readonly WorkerRecord[];
  readonly archiveOnly?: boolean;
  readonly finished: readonly SnapshotTaskSummary[];
  readonly cancelled: readonly SnapshotTaskSummary[];
  readonly selectedTaskId: string | null;
  readonly onSelectTask: (taskId: string, order: string[]) => void;
  /** Optional controlled open state so the quiet canvas button can expand it. */
  readonly open?: boolean;
  readonly onToggleOpen?: (next: boolean) => void;
}

export function StandaloneHistoryLedger({
  finished,
  cancelled,
  readingId,
  historyOnly = false,
  workers = [],
  archiveOnly = false,
  selectedTaskId,
  onSelectTask,
  open: controlledOpen,
  onToggleOpen,
}: StandaloneHistoryLedgerProps) {
  const context = useTaskCardFacts();
  const [internalOpen, setInternalOpen] = useState(false);
  const [cancelledChoice, setCancelledOpen] = useState<boolean | null>(null);
  const [expandedId, setExpandedId] = useState<string>();
  const [failedOnly, setFailedOnly] = useState(false);
  const isFailedTask = (task: SnapshotTaskSummary): boolean => {
    if (task.status === "failed") return true;
    const facts = context.factsById.get(task.id);
    return task.status === "finished" && Boolean(facts?.failed && facts.updatedAtMs >= task.updatedAtMs);
  };
  const failedCount = finished.filter(isFailedTask).length;
  const finishedCount = finished.length - failedCount;
  const totalCount = finished.length + cancelled.length;
  const archivedCount = finished.filter(isTaskArchived).length + cancelled.filter(isTaskArchived).length;
  const onlyArchived = archiveOnly || (totalCount > 0 && archivedCount === totalCount);
  const cancelledOpen = cancelledChoice ?? onlyArchived;

  const open = controlledOpen ?? internalOpen;
  const drawerId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const toggleOpen = (): void => {
    const next = !open;
    if (!next) savedScroll.current = scrollRef.current?.scrollTop ?? null;
    if (onToggleOpen) {
      onToggleOpen(next);
    } else {
      setInternalOpen(next);
    }
  };

  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState("");
  const deferredQuery = useDeferredValue(query);
  const searchTrigger = useRef<HTMLButtonElement>(null);
  const searchField = useRef<HTMLInputElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const savedScroll = useRef<number | null>(null);
  const workerNames = useMemo(() => new Map(workers.map(w => [w.workerId, workerLabel(w)])), [workers]);
  const term = deferredQuery.trim().toLowerCase();
  const workerName = (task: SnapshotTaskSummary) =>
    task.claimedWorkerId ? workerNames.get(task.claimedWorkerId) ?? shortId(task.claimedWorkerId) : "—";
  const [archiveChoice, setIncluded] = useState<boolean | null>(null);
  const included = archiveChoice ?? onlyArchived;
  const { finishedRows, cancelledRows } = useMemo(() => {
    const matchesTask = (task: SnapshotTaskSummary) => {
      if (!included && isTaskArchived(task)) return false;
      if (failedOnly && !isFailedTask(task)) return false;
      if (!term) return true;
      const wName = task.claimedWorkerId ? workerNames.get(task.claimedWorkerId) ?? shortId(task.claimedWorkerId) : "—";
      return [task.title, task.id, taskStateMeta(task.status).label, wName].some(value => value.toLowerCase().includes(term));
    };
    return {
      finishedRows: finished.filter(matchesTask),
      cancelledRows: failedOnly ? [] : cancelled.filter(matchesTask),
    };
  }, [finished, cancelled, included, failedOnly, term, workerNames]);
  const matchesCount = finishedRows.length + cancelledRows.length;
  const displayed = term || cancelledOpen ? [...finishedRows, ...cancelledRows] : finishedRows;
  const openTask = (id: string) => {
    savedScroll.current = scrollRef.current?.scrollTop ?? null;
    setHighlighted(undefined);
    onSelectTask(id, displayed.map(row => row.id));
  };
  function navigate(event: KeyboardEvent<HTMLElement>) {
    if (!open || !isPlainKey(event)) return;
    const target = event.target as HTMLElement;
    const searching = target === searchField.current;
    if (!searching && target !== trigger.current && !target.matches(".history-ledger-row")) return;
    if (searching && event.key === "Enter" && displayed.length) {
      event.preventDefault();
      openTask(displayed[0].id);
      return;
    }
    if (target.matches(".history-ledger-row") && event.key === "Escape" && searchOpen) {
      event.preventDefault();
      event.stopPropagation();
      searchField.current?.focus({ preventScroll: true });
      return;
    }
    if (searching && event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    const rows = scrollRef.current?.querySelectorAll<HTMLButtonElement>(".history-ledger-row");
    if (!rows?.length) return;
    const index = displayed.findIndex(task => task.id === target.dataset.taskId);
    const next = {
      Home: 0, End: rows.length - 1,
      ArrowUp: index < 0 ? rows.length - 1 : index - 1, ArrowDown: index + 1,
      k: index < 0 ? rows.length - 1 : Math.max(0, index - 1), j: index + 1,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    if (next < 0) searchField.current?.focus({ preventScroll: true });
    else rows[next]?.focus();
  }
  useLayoutEffect(() => {
    if (open && archiveChoice === null && onlyArchived) setIncluded(true);
  }, [open, archiveChoice, onlyArchived]);
  useLayoutEffect(() => {
    if (!open || savedScroll.current === null || !scrollRef.current) return;
    scrollRef.current.scrollTop = savedScroll.current;
    savedScroll.current = null;
  }, [open, selectedTaskId]);
  const lastRead = useRef<string | undefined>(undefined);
  const [highlighted, setHighlighted] = useState<string>();
  useLayoutEffect(() => {
    if (!open) return;
    if (readingId) { lastRead.current = readingId; return; }
    if (!lastRead.current) return;
    const id = lastRead.current;
    lastRead.current = undefined;
    setHighlighted(id);
    const row = Array.from(scrollRef.current?.querySelectorAll<HTMLButtonElement>(".history-ledger-row") ?? []).find(r => r.dataset.taskId === id);
    const frame = requestAnimationFrame(() => {
      if (!row?.isConnected || document.querySelector('[aria-modal="true"]')) return;
      row.scrollIntoView?.({block:"nearest"});
      row.focus({preventScroll:true});
    });
    return () => cancelAnimationFrame(frame);
  }, [readingId, open]);
  useLayoutEffect(() => {
    if (!open) return;
    const escape = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing ||
        document.querySelector('[role="dialog"], [role="menu"], [aria-modal="true"]')) return;
      event.preventDefault();
      toggleOpen();
      trigger.current?.focus({ preventScroll: true });
    };
    document.addEventListener("keydown", escape);
    return () => document.removeEventListener("keydown", escape);
  }, [open, toggleOpen]);
  const waveBuckets = useMemo(() => {
    if (finishedRows.length < 3) return null;
    const times = finishedRows.map(t => t.finishedAtMs ?? t.updatedAtMs);
    const minT = Math.min(...times);
    const maxT = Math.max(...times);
    const span = Math.max(1, maxT - minT);
    const N = 12;
    const buckets = Array.from({ length: N }, () => ({ ok: 0, failed: 0 }));
    for (const t of finishedRows) {
      const ts = t.finishedAtMs ?? t.updatedAtMs;
      const idx = Math.min(N - 1, Math.floor(((ts - minT) / span) * N));
      if (isFailedTask(t)) buckets[idx].failed += 1;
      else buckets[idx].ok += 1;
    }
    const peak = Math.max(1, ...buckets.map(b => b.ok + b.failed));
    return { buckets, peak, minT, maxT };
  }, [finishedRows]);
  if (totalCount === 0) {
    return null;
  }

  function renderRow(task: SnapshotTaskSummary) {
    const cancelled = task.status === "cancelled";
    const failed = isFailedTask(task);
    const warning = task.cancelState === "failed" || task.cancelState === "uncertain" ? task.cancelState : null;
    const model = selectTaskPresentation(task, context);
    const progress = model.progress.knownSteps > 0
      ? `${formatCount(model.progress.completedSteps)}/${formatCount(model.progress.knownSteps)}`
      : "—";
    const expanded = expandedId === task.id;
    const facts = context.factsById.get(task.id);
    const { observed } = task.rounds;
    return <li key={task.id}>
      <button type="button" className="history-preview-toggle" aria-label={`Result preview for ${model.title}`}
        aria-expanded={expanded} onClick={() => setExpandedId(expanded ? undefined : task.id)}>
        <ChevronRight size={14} aria-hidden className="history-ledger-chevron" data-open={expanded} />
      </button>
      <button type="button" className="history-ledger-row" data-task-id={task.id} aria-current={task.id === readingId ? "true" : undefined}
        data-reading={task.id === readingId || undefined} data-returned={task.id === highlighted || undefined} data-selected={task.id === selectedTaskId || undefined}
        onFocus={() => setHighlighted(task.id)} onClick={() => openTask(task.id)}>
        <span className="history-ledger-icon" data-tone={failed ? "failed" : task.status} title={failed ? "Failed" : model.statusLabel}>
          <TaskStatusIcon size={15} status={failed ? "failed" : model.statusTone} />
          {!failed && <span className="visually-hidden">{model.statusLabel}</span>}
        </span>
        <span className="history-ledger-row-title" data-cancelled={cancelled || undefined}>
          {model.archived && <span className="history-archive" title="Archived">
            <Archive size={12} aria-hidden /><span className="visually-hidden">Archived </span>
          </span>}
          {failed && <strong>Failed</strong>}
          <span className="history-task-name" title={model.title}>{model.title}</span> {warning && <small className="history-ledger-warn" title={CANCEL_STATE_LABELS[warning]}>{warning === "uncertain" ? "Uncertain" : "Failed"}</small>}
        </span>
        <span className="history-ledger-worker" title={task.claimedWorkerId ?? undefined}>
          {task.executorKind && <span className="slot-harness-glyph" role="img" title={harnessName(task.executorKind)}
            aria-label={harnessName(task.executorKind)}><HarnessGlyph kind={task.executorKind} /></span>}
          {task.claimedWorkerId && <WorkerMark id={task.claimedWorkerId} label={model.worker.label} osFamily={model.worker.osFamily} />}
          <span className="truncate">{model.worker.kind === "preferred" ? `Pref ${model.worker.label}` : workerName(task)}</span>
        </span>
        <span className="history-ledger-meta history-steps" title="Steps across rounds">
          <ListChecks size={13} aria-hidden /><span className="visually-hidden">Steps </span>
          {progress}
        </span>
        <span className="history-ledger-meta history-duration" title="Duration">
          <Clock3 size={12} aria-hidden /><span className="visually-hidden">Duration </span>{model.duration ?? "—"}
        </span>
        <span className="history-ledger-meta history-updated"><span className="visually-hidden">Updated </span>{model.relativeTime}</span>
      </button>
      {expanded && <div className="history-preview" ref={context.observeCard} data-task-id={task.id}>
        <div className="tabular">
          {formatCount(observed)} {observed === 1 ? "round" : "rounds"} · {formatCount(task.activityCount)} {task.activityCount === 1 ? "event" : "events"}
        </div>
        <p>{facts === null ? "Task result unavailable."
          : !facts || facts.updatedAtMs < task.updatedAtMs ? "Loading task result…"
          : model.resultPreview || "No task result reported."}</p>
      </div>}
    </li>;
  }

  return (
    <section
      className="history-ledger"
      data-open={open}
      aria-label="History ledger"
      onKeyDown={navigate}
    >
      <HistoryResize historyOnly={historyOnly} open={open} controls={drawerId} onToggle={toggleOpen} />
      <button
        type="button"
        ref={trigger}
        className="history-ledger-toggle"
        aria-expanded={open}
        aria-controls={drawerId}
        onClick={toggleOpen}
      >
        <History size={16} aria-hidden />
        <ChevronRight
          size={13}
          strokeWidth={2}
          className="history-ledger-chevron"
          data-open={open}
          aria-hidden="true"
        />
        <span className="history-ledger-title">History</span>
        <span aria-hidden className="dock-history-total">{formatCount(totalCount)}</span>
        <span className="history-ledger-counts tabular">
          {open && (term || (!included && archivedCount > 0))
            ? `${matchesCount} of ${totalCount} ${term ? "matching" : "included"}`
            : [finishedCount > 0 && `${finishedCount} finished`, failedCount > 0 && `${failedCount} failed`, cancelled.length > 0 && `${cancelled.length} cancelled`]
              .filter(Boolean).join(" · ")}
        </span>
      </button>

      <div id={drawerId} className="history-ledger-drawer" data-open={open} aria-hidden={!open} inert={!open}>
        <div className="history-ledger-drawer-inner">
          {open ? (
            <>
              <header className="history-ledger-header">
                <div className="dock-history-head">
                  <span role="status" aria-atomic="true">{matchesCount} of {totalCount}<span className="visually-hidden"> tasks in History</span></span>
                </div>
                <div className="history-ledger-tools">
                  {failedCount > 0 && (
                    <button
                      type="button"
                      className={failedOnly ? "hub-pill hub-pill-accent" : "hub-pill"}
                      aria-pressed={failedOnly}
                      onClick={() => setFailedOnly(v => !v)}
                    >
                      Failed only ({formatCount(failedCount)})
                    </button>
                  )}
                  <ArchiveToggle count={archivedCount} included={included} onChange={setIncluded} />
                  {searchOpen && <input ref={searchField} autoFocus type="search" aria-label="Search history" placeholder="Task or worker…"
                    value={query} onChange={e => setQuery(e.target.value)}
                    onKeyDown={event => {
                      if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
                      event.preventDefault();
                      event.stopPropagation();
                      if (query) setQuery("");
                      else {
                        setSearchOpen(false);
                        searchTrigger.current?.focus({ preventScroll: true });
                      }
                    }} />}
                  <IconButton ref={searchTrigger} label={searchOpen ? "Close history search" : "Search history"} aria-expanded={searchOpen}
                    onClick={() => { setSearchOpen(!searchOpen); setQuery(""); }}>{searchOpen ? <SearchX size={14} /> : <Search size={14} />}</IconButton>
                  <IconButton label="Close history" onClick={() => { toggleOpen(); trigger.current?.focus({preventScroll:true}); }}><X size={16} /></IconButton>
                </div>
              </header>
              <div className="history-ledger-body" ref={scrollRef}>
                {waveBuckets && (
                  <div className="history-wave-strip" aria-hidden="true">
                    <div className="history-wave-bars">
                      {waveBuckets.buckets.map((b, i) => {
                        const total = b.ok + b.failed;
                        const h = total === 0 ? 3 : Math.max(6, Math.round((total / waveBuckets.peak) * 28));
                        return (
                          <span
                            key={i}
                            className="history-wave-bar"
                            data-failed={b.failed > 0 || undefined}
                            style={{ height: `${h}px` }}
                            title={total ? `${b.ok} finished${b.failed ? ` · ${b.failed} failed` : ""}` : "0"}
                          />
                        );
                      })}
                    </div>
                    <span className="history-wave-caption tabular">
                      {formatCompactDateTime(waveBuckets.minT)} → {formatCompactDateTime(waveBuckets.maxT)} · {formatCount(finishedCount)} finished{failedCount > 0 ? ` · ${formatCount(failedCount)} failed` : ""}
                    </span>
                  </div>
                )}
                <div className="history-ledger-columns" aria-hidden="true">
                  <span/><span>Task</span><span>Worker</span><span>Steps</span><span>Duration</span><span>Updated</span>
                </div>
                <ul className="history-ledger-list">{finishedRows.map(renderRow)}</ul>
                {cancelledRows.length > 0 && <div className="history-ledger-cancelled">
                  <button type="button" className="history-ledger-subtoggle" aria-expanded={Boolean(term) || cancelledOpen} disabled={Boolean(term)}
                    onClick={() => setCancelledOpen(!cancelledOpen)}><ChevronRight size={12} className="history-ledger-chevron" data-open={Boolean(term) || cancelledOpen} />Cancelled ({cancelledRows.length})</button>
                  {(term || cancelledOpen) && <ul className="history-ledger-list">{cancelledRows.map(renderRow)}</ul>}
                </div>}
                {!finishedRows.length && !cancelledRows.length && <p className="detail-empty">{!included && archivedCount === totalCount ? "All tasks in this history are archived." : "No matching tasks."}</p>}
              </div>
            </>
          ) : null}
        </div>
      </div>
    </section>
  );
}
