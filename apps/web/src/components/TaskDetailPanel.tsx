/**
 * Read-only Task Detail pane with five segmented tabs: Overview, Tree & Deps,
 * Claim & Run, Activity, and JSON. Every write entry point (Submit / Finish /
 * Cancel / Subtask / Copy-Retry) belongs to the CLI, not this UI.
 *
 * The panel orchestrates: it owns the tab, the Result reader overlay and its
 * focus/scroll restoration, the Activity page lifecycle, the failure notice,
 * and the header. Each tab is a small view with narrow props (`./taskDetail/`),
 * and the ancestry/mini-tree projections are React-free
 * (`./taskDetail/projections`).
 *
 * Facts come from the Hub and the Harness only. `finished` reads "Handling
 * ended", cancellation states such as `uncertain` stay visible, and a missing
 * claim, run record, Progress, or Activity is stated explicitly instead of
 * being guessed.
 */

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ReactNode, RefObject } from "react";
import { Inbox, RotateCcw } from "lucide-react";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord, TaskTreeResponse } from "../api/types";
import type { ActivityHint } from "../state/useTaskActivity";
import { useActivityAutoRead, useTaskActivity } from "../state/useTaskActivity";
import { ResultReader } from "./ResultReader";
import { DetailErrorNotice } from "./taskDetail/DetailErrorNotice";
import {
  LoadedDetailHeader,
  PendingDetailHeader,
} from "./taskDetail/DetailHeader";
import { OverviewView } from "./taskDetail/OverviewView";
import { TreeView } from "./taskDetail/TreeView";
import { ClaimRunTabView } from "./taskDetail/ClaimRunTabView";
import { ActivityTabView } from "./taskDetail/ActivityTabView";
import { JsonTabView } from "./taskDetail/JsonTabView";

type DetailTab = "overview" | "tree" | "delivery" | "activity" | "json";

const DETAIL_TABS: readonly { id: DetailTab; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "tree", label: "Tree & Deps" },
  { id: "delivery", label: "Claim & Run" },
  { id: "activity", label: "Activity" },
  { id: "json", label: "JSON" },
];

export interface TaskDetailPanelProps {
  readonly selectedTaskId: string | null;
  readonly summary: SnapshotTaskSummary | null;
  readonly task: TaskRecord | null;
  readonly tree: TaskTreeResponse | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onClose: () => void;
  readonly onSelectTask: (taskId: string) => void;
  readonly onCopyText: (label: string, text: string) => void;
  /** Re-read the current selection without dropping what is already shown. */
  readonly onRetry: () => void;
  /** Dismiss the failure notice and keep the panel open. */
  readonly onDismissError: () => void;
  /** The live Hub session client, so the Activity tab can page its timeline. */
  readonly clientRef: RefObject<HubClient | null>;
  /** Dev-only visual preview rendered above the Overview tab content. */
  readonly progressPreview?: ReactNode;
  /** Latest `task.activity` hint from the Hub session, if any. */
  readonly activityHint?: ActivityHint | null;
}

export function TaskDetailPanel(props: TaskDetailPanelProps) {
  const {
    selectedTaskId,
    summary,
    task,
    tree,
    loading,
    error,
    onClose,
    onSelectTask,
    onCopyText,
    onRetry,
    onDismissError,
    clientRef,
    progressPreview,
    activityHint = null,
  } = props;

  const [tab, setTab] = useState<DetailTab>("overview");
  const progressSummary = summary?.progressSummary ?? null;

  const selectionId = selectedTaskId ?? task?.id ?? null;

  // A new Task selection always starts on Overview.
  useEffect(() => {
    setTab("overview");
  }, [selectionId]);

  // Activity belongs to the selected Task; it is read only when its tab is open.
  // A `task.activity` hint for this Task re-reads the loaded range, including an
  // item corrected in place at the same `seq` (and beyond the first page).
  const activity = useTaskActivity({ taskId: selectionId, clientRef });
  useActivityAutoRead(activity, {
    taskId: selectionId,
    activityCount: task?.activityCount ?? 0,
    active: tab === "activity" && task !== null,
    hint: activityHint,
  });

  // Result reader: modally over the Inspector, without touching the tab or the
  // Overview reading position. Closing restores both focus and scroll.
  const [readerOpen, setReaderOpen] = useState(false);
  const detailBodyRef = useRef<HTMLDivElement | null>(null);
  const readerTriggerRef = useRef<HTMLButtonElement | null>(null);
  const readerScrollRef = useRef(0);
  const readerWasOpenRef = useRef(false);

  const openReader = useCallback(() => {
    readerScrollRef.current = detailBodyRef.current?.scrollTop ?? 0;
    readerWasOpenRef.current = true;
    setReaderOpen(true);
  }, []);

  const closeReader = useCallback(() => {
    setReaderOpen(false);
  }, []);

  useLayoutEffect(() => {
    if (readerOpen || !readerWasOpenRef.current) {
      return;
    }
    readerWasOpenRef.current = false;
    const body = detailBodyRef.current;
    if (body !== null) {
      body.scrollTop = readerScrollRef.current;
    }
    if (readerTriggerRef.current?.isConnected) {
      // Focusing first would scroll the trigger into view and discard the
      // restored reading position in a real browser.
      readerTriggerRef.current.focus({ preventScroll: true });
      if (body !== null) {
        body.scrollTop = readerScrollRef.current;
      }
    }
  }, [readerOpen]);

  if (selectionId === null) {
    return (
      <aside className="detail-pane" aria-label="Task detail">
        <div className="pane-empty">
          <Inbox size={20} aria-hidden="true" />
          <span className="pane-empty-title">No Task selected</span>
          <span>Select a Task to inspect its Overview, Tree &amp; Deps, Claim &amp; Run, and Activity.</span>
        </div>
      </aside>
    );
  }

  if (task === null) {
    // Snapshot facts are enough to keep the header honest while the full read
    // loads or after it failed: the Task never appears to be unselected.
    return (
      <aside className="detail-pane" aria-label="Task detail">
        <PendingDetailHeader
          title={summary?.title || summary?.id || selectionId}
          status={summary?.status ?? null}
          taskId={selectionId}
          loading={loading}
          onClose={onClose}
        />
        <div className="detail-body">
          {error === null ? (
            loading ? (
              <div className="loading-state" role="status">
                Loading Task…
              </div>
            ) : (
              <div className="detail-fallback">
                <p className="detail-empty">Details are not loaded.</p>
                <button type="button" className="button button-sm" onClick={onRetry}>
                  <RotateCcw size={12} aria-hidden="true" />
                  <span>Load Task</span>
                </button>
              </div>
            )
          ) : (
            <DetailErrorNotice
              message={error}
              busy={loading}
              onRetry={onRetry}
              onDismiss={onDismissError}
            />
          )}
        </div>
      </aside>
    );
  }

  return (
    <aside className="detail-pane" aria-label="Task detail">
      <LoadedDetailHeader
        task={task}
        tree={tree}
        loading={loading}
        copyId={() => onCopyText("Task ID", task.id)}
        onSelectTask={onSelectTask}
        onClose={onClose}
      />

      <div className="detail-tabs" role="tablist" aria-label="Task detail sections">
        {DETAIL_TABS.map((entry) => (
          <button
            key={entry.id}
            type="button"
            role="tab"
            id={`detail-tab-${entry.id}`}
            className="detail-tab"
            data-active={tab === entry.id}
            aria-selected={tab === entry.id}
            aria-controls="detail-tabpanel"
            tabIndex={tab === entry.id ? 0 : -1}
            onClick={() => setTab(entry.id)}
          >
            {entry.label}
          </button>
        ))}
      </div>

      <div
        className="detail-body"
        id="detail-tabpanel"
        role="tabpanel"
        aria-labelledby={`detail-tab-${tab}`}
        ref={detailBodyRef}
      >
        {error === null ? null : (
          <DetailErrorNotice
            message={error}
            busy={loading}
            onRetry={onRetry}
            onDismiss={onDismissError}
          />
        )}

        {tab === "overview" && (
          <>
            {progressPreview}
            <OverviewView
              task={task}
              progressSummary={progressSummary}
              onCopyText={onCopyText}
              onOpenReader={openReader}
              readerTriggerRef={readerTriggerRef}
              onSelectTask={onSelectTask}
            />
          </>
        )}
        {tab === "tree" && <TreeView task={task} tree={tree} onSelectTask={onSelectTask} />}
        {tab === "delivery" && (
          <ClaimRunTabView task={task} progressSummary={progressSummary} />
        )}
        {tab === "activity" && (
          <ActivityTabView task={task} activity={activity} onCopyText={onCopyText} />
        )}
        {tab === "json" && <JsonTabView task={task} onCopyText={onCopyText} />}
      </div>

      {readerOpen && task.resultMarkdown !== null ? (
        <ResultReader
          title={task.task.title}
          markdown={task.resultMarkdown}
          recordedAtMs={task.resultRecordedAtMs}
          onCopyText={onCopyText}
          onRequestClose={closeReader}
        />
      ) : null}
    </aside>
  );
}
