/**
 * Collapsible Bottom History Ledger (outside canvas transform).
 *
 * Docked to the bottom of the Topology column, collapsed by default so the
 * infinite 2D Topology canvas keeps full vertical breathing room. Renders
 * isolated terminal Tasks (`finished` newest-first, plus a nested collapsible
 * `Cancelled` tombstone section collapsed by default) in crisp 1:1 DOM.
 */

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Ban, CheckCircle2, ChevronRight, Search, X } from "lucide-react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { CANCEL_STATE_LABELS, formatDuration } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { shortId } from "../../model/shortId";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { useTaskCardFacts } from "../../state/TaskCardFacts";

export interface StandaloneHistoryLedgerProps {
  readonly workers?: readonly WorkerRecord[];
  readonly finderTarget?: string | null;
  readonly onFinderFocus?: () => void;
  readonly finished: readonly SnapshotTaskSummary[];
  readonly cancelled: readonly SnapshotTaskSummary[];
  readonly selectedTaskId: string | null;
  readonly onSelectTask: (taskId: string, order: string[]) => void;
  /** Optional controlled open state so the quiet canvas button can expand it. */
  readonly open?: boolean;
  readonly onToggleOpen?: (next: boolean) => void;
}

function durationText(task: SnapshotTaskSummary): string | null {
  if (
    task.finishedAtMs === null ||
    !Number.isFinite(task.createdAtMs) ||
    !Number.isFinite(task.finishedAtMs)
  ) {
    return null;
  }
  return formatDuration(task.createdAtMs, task.finishedAtMs);
}

export function StandaloneHistoryLedger({
  finished,
  cancelled,
  workers = [],
  selectedTaskId,
  onSelectTask,
  finderTarget,
  onFinderFocus,
  open: controlledOpen,
  onToggleOpen,
}: StandaloneHistoryLedgerProps) {
  const context = useTaskCardFacts();
  const [internalOpen, setInternalOpen] = useState(false);
  const [cancelledOpen, setCancelledOpen] = useState(false);

  const open = controlledOpen ?? internalOpen;
  const toggleOpen = (): void => {
    const next = !open;
    if (onToggleOpen) {
      onToggleOpen(next);
    } else {
      setInternalOpen(next);
    }
  };

  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState("");
  const scrollRef = useRef<HTMLDivElement>(null);
  const savedScroll = useRef<number | null>(null);
  const workerNames = useMemo(() => new Map(workers.map(w => [w.workerId, workerLabel(w)])), [workers]);
  const term = query.trim().toLowerCase();
  function workerName(task: SnapshotTaskSummary) {
    return task.claimedWorkerId ? workerNames.get(task.claimedWorkerId) ?? shortId(task.claimedWorkerId) : "—";
  }
  const matches = (task: SnapshotTaskSummary) => !term || [task.title, task.id, task.status, workerName(task)].some(value => value.toLowerCase().includes(term));
  const finishedRows = finished.filter(matches);
  const cancelledRows = cancelled.filter(matches);
  useLayoutEffect(() => {
    if (savedScroll.current !== null && scrollRef.current) scrollRef.current.scrollTop = savedScroll.current;
    savedScroll.current = null;
  }, [selectedTaskId]);
  const ledgerRef = useRef<HTMLElement>(null);
  useEffect(() => {
    if (!open || !finderTarget) return;
    if (query) { setQuery(""); return; }
    if (!cancelledOpen && cancelled.some(task => task.id === finderTarget)) {
      setCancelledOpen(true);
      return;
    }
    const row = ledgerRef.current?.querySelector<HTMLElement>(`[data-task-id="${CSS.escape(finderTarget)}"]`);
    if (row) {
      row.focus();
      onFinderFocus?.();
    }
  }, [open, finderTarget, cancelledOpen, cancelled, onFinderFocus, query]);

  const totalCount = finished.length + cancelled.length;
  if (totalCount === 0) {
    return null;
  }

  function renderRow(task: SnapshotTaskSummary) {
    const cancelled = task.status === "cancelled";
    const Icon = cancelled ? Ban : CheckCircle2;
    const warning = task.cancelState === "failed" || task.cancelState === "uncertain" ? task.cancelState : null;
    const model = selectTaskPresentation(task, context);
    const steps = model.progress;
    return <li key={task.id}>
      <button type="button" className="history-ledger-row" data-task-id={task.id} data-selected={task.id === selectedTaskId || undefined}
        onClick={() => {
          savedScroll.current = scrollRef.current?.scrollTop ?? null;
          onSelectTask(task.id, [...finishedRows, ...(term || cancelledOpen ? cancelledRows : [])].map(row => row.id));
        }}>
        <Icon size={13} className="history-ledger-icon" data-tone={task.status} aria-hidden="true" />
        <span className="history-ledger-row-title" data-cancelled={cancelled || undefined}>
          {model.title} {warning && <small className="history-ledger-warn" title={CANCEL_STATE_LABELS[warning]}>{warning === "uncertain" ? "Uncertain" : "Failed"}</small>}
        </span>
        <span className="history-ledger-worker truncate" title={task.claimedWorkerId ?? undefined}>{model.worker.kind === "preferred" ? `Pref ${model.worker.label}` : workerName(task)}</span>
        <span className="history-ledger-meta">{steps?.totalSteps ? `${steps.resolvedSteps}/${steps.totalSteps}` : "—"}</span>
        <span className="history-ledger-meta">{durationText(task) ?? "—"}</span>
        <span className="history-ledger-meta">{model.relativeTime}</span>
      </button>
    </li>;
  }

  return (
    <section
      ref={ledgerRef}
      className="history-ledger"
      data-open={open}
      aria-label="History ledger"
    >
      <button
        type="button"
        className="history-ledger-toggle"
        aria-expanded={open}
        onClick={toggleOpen}
      >
        <ChevronRight
          size={13}
          strokeWidth={2}
          className="history-ledger-chevron"
          data-open={open}
          aria-hidden="true"
        />
        <span className="history-ledger-title">History</span>
        <span className="history-ledger-counts tabular">
          {finished.length} finished
          {cancelled.length > 0 ? ` · ${cancelled.length} cancelled` : ""}
        </span>
      </button>

      <div className="history-ledger-drawer" data-open={open} aria-hidden={!open}>
        <div className="history-ledger-drawer-inner">
          {open ? (
            <>
              <div className="history-ledger-tools">
                {searchOpen && <input autoFocus type="search" aria-label="Search history" placeholder="Search tasks or workers…" value={query} onChange={e => setQuery(e.target.value)} />}
                <button type="button" className="icon-button" aria-label={searchOpen ? "Close history search" : "Search history"} aria-expanded={searchOpen}
                  onClick={() => { setSearchOpen(!searchOpen); setQuery(""); }}>{searchOpen ? <X size={14} /> : <Search size={14} />}</button>
              </div>
              <div className="history-ledger-body" ref={scrollRef}>
                <div className="history-ledger-columns" aria-hidden="true">
                  <span/><span>Task</span><span>Worker</span><span>Steps</span><span>Duration</span><span>Updated</span>
                </div>
                <ul className="history-ledger-list">{finishedRows.map(renderRow)}</ul>
                {cancelledRows.length > 0 && <div className="history-ledger-cancelled">
                  <button type="button" className="history-ledger-subtoggle" aria-expanded={Boolean(term) || cancelledOpen} disabled={Boolean(term)}
                    onClick={() => setCancelledOpen(!cancelledOpen)}><ChevronRight size={12} className="history-ledger-chevron" data-open={Boolean(term) || cancelledOpen} />Cancelled ({cancelledRows.length})</button>
                  {(term || cancelledOpen) && <ul className="history-ledger-list">{cancelledRows.map(renderRow)}</ul>}
                </div>}
                {!finishedRows.length && !cancelledRows.length && <p className="detail-empty">No matching tasks.</p>}
              </div>
            </>
          ) : null}
        </div>
      </div>
    </section>
  );
}
