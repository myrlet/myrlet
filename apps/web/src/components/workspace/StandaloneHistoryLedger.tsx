/**
 * Collapsible Bottom History Ledger (outside canvas transform).
 *
 * Shared by both layouts. Terminal rows are newest first, with cancelled
 * tasks grouped in their own disclosure. Archive-only spaces start expanded.
 */

import { WorkerMark } from "../workers/WorkerMark";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { ArchiveToggle } from "./ArchiveToggle";
import { isTaskArchived } from "../../model/taskFilters";
import { useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Archive, Ban, CheckCircle2, ChevronRight, Clock3, ListChecks, Search, X } from "lucide-react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { CANCEL_STATE_LABELS, formatDuration, formatRoundStepCounts, taskStateMeta } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { shortId } from "../../model/shortId";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { useTaskCardFacts } from "../../state/TaskCardFacts";

export interface StandaloneHistoryLedgerProps {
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
  archiveOnly = false,
  selectedTaskId,
  onSelectTask,
  open: controlledOpen,
  onToggleOpen,
}: StandaloneHistoryLedgerProps) {
  const context = useTaskCardFacts();
  const [internalOpen, setInternalOpen] = useState(false);
  const [cancelledChoice, setCancelledOpen] = useState<boolean | null>(null);
  const totalCount = finished.length + cancelled.length;
  const archivedCount = finished.filter(isTaskArchived).length + cancelled.filter(isTaskArchived).length;
  const onlyArchived = archiveOnly || (totalCount > 0 && archivedCount === totalCount);
  const cancelledOpen = cancelledChoice ?? onlyArchived;

  const open = controlledOpen ?? internalOpen;
  const drawer = useRef<HTMLDivElement>(null);
  const [retainRows, setRetainRows] = useState(false);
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
  const searchTrigger = useRef<HTMLButtonElement>(null);
  const searchField = useRef<HTMLInputElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const savedScroll = useRef<number | null>(null);
  const workerNames = useMemo(() => new Map(workers.map(w => [w.workerId, workerLabel(w)])), [workers]);
  const term = query.trim().toLowerCase();
  function workerName(task: SnapshotTaskSummary) {
    return task.claimedWorkerId ? workerNames.get(task.claimedWorkerId) ?? shortId(task.claimedWorkerId) : "—";
  }
  const [archiveChoice, setIncluded] = useState<boolean | null>(null);
  const included = archiveChoice ?? onlyArchived;
  const matches = (task: SnapshotTaskSummary) => (included || !isTaskArchived(task)) && (!term || [task.title, task.id, taskStateMeta(task).label, workerName(task)].some(value => value.toLowerCase().includes(term)));
  const finishedRows = finished.filter(matches);
  const cancelledRows = cancelled.filter(matches);
  const matchesCount = finishedRows.length + cancelledRows.length;
  const displayed = term || cancelledOpen ? [...finishedRows, ...cancelledRows] : finishedRows;
  const openTask = (id: string) => {
    savedScroll.current = scrollRef.current?.scrollTop ?? null;
    onSelectTask(id, displayed.map(row => row.id));
  };
  function navigate(event: KeyboardEvent<HTMLDivElement>) {
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || event.nativeEvent.isComposing) return;
    const target = event.target as HTMLElement;
    const searching = target === searchField.current;
    if (!searching && !target.matches(".history-ledger-row")) return;
    if (searching && event.key === "Enter" && displayed.length) {
      event.preventDefault();
      openTask(displayed[0].id);
      return;
    }
    if (!searching && event.key === "Escape" && searchOpen) {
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
      Home: 0, End: rows.length - 1, ArrowUp: searching ? rows.length - 1 : index - 1, ArrowDown: index + 1,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    if (next < 0) searchField.current?.focus({ preventScroll: true });
    else rows[next]?.focus();
  }
  // Remove the rows only after the actual collapse transition. Reopening
  // cancels that cleanup; reduced motion needs no timer or delayed focus.
  useLayoutEffect(() => {
    if (open) {
      setRetainRows(true);
      if (archiveChoice === null && onlyArchived) setIncluded(true);
      return;
    }
    if (!retainRows) return;
    const transitions = drawer.current?.getAnimations?.() ?? [];
    if (!transitions.length) {
      setRetainRows(false);
      return;
    }
    let cancelled = false;
    void Promise.allSettled(transitions.map(animation => animation.finished)).then(() => {
      if (!cancelled) setRetainRows(false);
    });
    return () => { cancelled = true; };
  }, [open, retainRows, archiveChoice, onlyArchived]);
  useLayoutEffect(() => {
    if (!open || savedScroll.current === null || !scrollRef.current) return;
    scrollRef.current.scrollTop = savedScroll.current;
    savedScroll.current = null;
  }, [open, selectedTaskId]);
  if (totalCount === 0) {
    return null;
  }

  function renderRow(task: SnapshotTaskSummary) {
    const cancelled = task.status === "cancelled";
    const Icon = cancelled ? Ban : CheckCircle2;
    const warning = task.cancelState === "failed" || task.cancelState === "uncertain" ? task.cancelState : null;
    const model = selectTaskPresentation(task, context);
    const steps = task.rounds;
    return <li key={task.id}>
      <button type="button" className="history-ledger-row" data-task-id={task.id} data-selected={task.id === selectedTaskId || undefined}
        onClick={() => openTask(task.id)}>
        <Icon size={13} className="history-ledger-icon" data-tone={task.status} aria-hidden="true" />
        <span className="history-ledger-row-title" data-cancelled={cancelled || undefined}>
          {model.archived && <span className="history-archive" title="Archived">
            <Archive size={12} aria-hidden /><span className="visually-hidden">Archived </span>
          </span>}
          {task.kind === "coordination" && (
            <span className="list-panel-archived-tag mr-1" title={taskStateMeta(task).description}>Group</span>
          )}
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
          {steps.knownSteps > 0 ? formatRoundStepCounts(steps) : "—"}
        </span>
        <span className="history-ledger-meta history-duration" title="Duration">
          <Clock3 size={12} aria-hidden /><span className="visually-hidden">Duration </span>{durationText(task) ?? "—"}
        </span>
        <span className="history-ledger-meta history-updated"><span className="visually-hidden">Updated </span>{model.relativeTime}</span>
      </button>
    </li>;
  }

  return (
    <section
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
          {open && (term || (!included && archivedCount > 0))
            ? `${matchesCount} of ${totalCount} ${term ? "matching" : "included"}`
            : [finished.length > 0 && `${finished.length} finished`, cancelled.length > 0 && `${cancelled.length} cancelled`]
              .filter(Boolean).join(" · ")}
        </span>
      </button>

      <div ref={drawer} className="history-ledger-drawer" data-open={open} aria-hidden={!open} inert={!open}>
        <div className="history-ledger-drawer-inner" onKeyDown={navigate}>
          {open || retainRows ? (
            <>
              <div className="history-ledger-tools">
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
                <button type="button" ref={searchTrigger} className="icon-button" aria-label={searchOpen ? "Close history search" : "Search history"} aria-expanded={searchOpen}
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
                {!finishedRows.length && !cancelledRows.length && <p className="detail-empty">{!included && archivedCount === totalCount ? "All tasks in this history are archived." : "No matching tasks."}</p>}
              </div>
            </>
          ) : null}
        </div>
      </div>
    </section>
  );
}
