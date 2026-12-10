/**
 * Collapsible Bottom History Ledger (outside canvas transform).
 *
 * Docked to the bottom of the Topology column, collapsed by default so the
 * infinite 2D Topology canvas keeps full vertical breathing room. Renders
 * isolated terminal Tasks (`finished` newest-first, plus a nested collapsible
 * `Cancelled` tombstone section collapsed by default) in crisp 1:1 DOM.
 */

import { useEffect, useRef, useState } from "react";
import { Ban, CheckCircle2, ChevronRight, FileText } from "lucide-react";

import type { SnapshotTaskSummary } from "../../api/types";
import { CANCEL_STATE_LABELS, formatDuration, formatRelativeTime } from "../../format";
import { taskDisplayTitle } from "../../model/taskDisplay";

export interface StandaloneHistoryLedgerProps {
  readonly finderTarget?: string | null;
  readonly onFinderFocus?: () => void;
  readonly finished: readonly SnapshotTaskSummary[];
  readonly cancelled: readonly SnapshotTaskSummary[];
  readonly selectedTaskId: string | null;
  readonly onSelectTask: (taskId: string) => void;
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
  selectedTaskId,
  onSelectTask,
  finderTarget,
  onFinderFocus,
  open: controlledOpen,
  onToggleOpen,
}: StandaloneHistoryLedgerProps) {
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

  const ledgerRef = useRef<HTMLElement>(null);
  useEffect(() => {
    if (!open || !finderTarget) return;
    if (!cancelledOpen && cancelled.some(task => task.id === finderTarget)) {
      setCancelledOpen(true);
      return;
    }
    const row = ledgerRef.current?.querySelector<HTMLElement>(`[data-task-id="${CSS.escape(finderTarget)}"]`);
    if (row) {
      row.focus();
      onFinderFocus?.();
    }
  }, [open, finderTarget, cancelledOpen, cancelled, onFinderFocus]);

  const totalCount = finished.length + cancelled.length;
  if (totalCount === 0) {
    return null;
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
            <div className="history-ledger-body">
              {finished.length > 0 ? (
                <ul className="history-ledger-list" role="list">
                  {finished.map((task) => {
                    const duration = durationText(task);
                    const hasSteps =
                      task.progressSummary !== null && task.progressSummary.totalSteps > 0;
                    return (
                      <li key={task.id} className="history-ledger-item">
                        <button
                          type="button"
                          className="history-ledger-row"
                          data-task-id={task.id}
                          data-selected={selectedTaskId === task.id || undefined}
                          onClick={() => onSelectTask(task.id)}
                        >
                          <CheckCircle2
                            size={13}
                            strokeWidth={1.85}
                            className="history-ledger-icon"
                            data-tone="finished"
                            aria-hidden="true"
                          />
                          <span className="history-ledger-row-title">
                            {taskDisplayTitle(task)}
                          </span>
                          <span
                            className="history-ledger-space"
                            title={task.spaceId || undefined}
                          >
                            {task.spaceId}
                          </span>
                          {hasSteps ? (
                            <span className="history-ledger-pill tabular">
                              <FileText size={10} strokeWidth={1.75} aria-hidden="true" />
                              {task.progressSummary!.resolvedSteps}/{task.progressSummary!.totalSteps}
                            </span>
                          ) : (
                            <span className="history-ledger-cell" aria-hidden="true" />
                          )}
                          {duration ? (
                            <span className="history-ledger-meta tabular">{duration}</span>
                          ) : (
                            <span className="history-ledger-cell" aria-hidden="true" />
                          )}
                          <span className="history-ledger-meta history-ledger-updated tabular">
                            {formatRelativeTime(task.updatedAtMs)}
                          </span>
                        </button>
                      </li>
                    );
                  })}
                </ul>
              ) : null}

              {cancelled.length > 0 ? (
                <div className="history-ledger-cancelled">
                  <button
                    type="button"
                    className="history-ledger-subtoggle"
                    aria-expanded={cancelledOpen}
                    onClick={() => setCancelledOpen((current) => !current)}
                  >
                    <ChevronRight
                      size={12}
                      strokeWidth={2}
                      className="history-ledger-chevron"
                      data-open={cancelledOpen}
                      aria-hidden="true"
                    />
                    <span>Cancelled ({cancelled.length})</span>
                  </button>
                  {cancelledOpen ? (
                    <ul className="history-ledger-list history-ledger-list-cancelled" role="list">
                      {cancelled.map((task) => {
                        const uncertain =
                          task.cancelState === "uncertain" || task.cancelState === "failed";
                        return (
                          <li key={task.id} className="history-ledger-item">
                            <button
                              type="button"
                              className="history-ledger-row history-ledger-row-tombstone"
                              data-task-id={task.id}
                              data-selected={selectedTaskId === task.id || undefined}
                              onClick={() => onSelectTask(task.id)}
                            >
                              <Ban
                                size={12}
                                strokeWidth={1.85}
                                className="history-ledger-icon"
                                data-tone="cancelled"
                                aria-hidden="true"
                              />
                              <span className="history-ledger-row-title history-ledger-title-cancelled">
                                {taskDisplayTitle(task)}
                              </span>
                              <span
                                className="history-ledger-space"
                                title={task.spaceId || undefined}
                              >
                                {task.spaceId}
                              </span>
                              {uncertain && task.cancelState ? (
                                <span className="history-ledger-warn" title={CANCEL_STATE_LABELS[task.cancelState]}>
                                  {task.cancelState === "uncertain" ? "Uncertain" : "Failed"}
                                </span>
                              ) : (
                                <span className="history-ledger-cell" aria-hidden="true" />
                              )}
                              <span className="history-ledger-meta history-ledger-duration" aria-hidden="true" />
                              <span className="history-ledger-meta history-ledger-updated tabular">
                                {formatRelativeTime(task.updatedAtMs)}
                              </span>
                            </button>
                          </li>
                        );
                      })}
                    </ul>
                  ) : null}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
      </div>
    </section>
  );
}
