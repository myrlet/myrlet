import "./inbox.css";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { ArrowUpRight, ChevronRight, ChevronUp, Info, Mail, MailOpen, MessageSquare } from "lucide-react";
import type { InboxMessage, SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { formatCompactDateTime, formatTimestamp } from "../format";
import { compactInboxPreview, inboxSemantic } from "../model/triage";
import { workerOsFamily } from "../model/workerInventory";
import { workerLabel } from "../model/workerPresence";
import { useTaskClock } from "../state/TaskClockContext";
import type { useInbox } from "../state/useInbox";
import { Popover } from "../shared/ui/Popover";
import { isPlainKey } from "../shared/ui/isPlainKey";
import { WorkspaceDrawer } from "./workspace/WorkspaceDrawer";
import { InboxDecision, type DecisionDraft } from "./InboxDecision";
import { InboxListSkeleton } from "../shared/ui/Skeleton";
import { WorkerMark } from "./workers/WorkerMark";
import { MarkdownText } from "./taskDetail/MarkdownText";

type InboxState = ReturnType<typeof useInbox>;
type InboxProp = Pick<InboxState, "messages" | "hasUnread" | "olderMatch" | "hasMore" | "loading" | "marker" | "error" | "load" | "toggleRead"> & Partial<InboxState>;
interface Props {
  inbox: InboxProp;
  workers: readonly WorkerRecord[];
  tasks: readonly SnapshotTaskSummary[];
  connected: boolean;
  readOnly?: boolean;
  pendingFirst?: boolean;
  onPreview?: (id: string | null) => void;
  focusMessageId?: string;
  focusTaskId?: string | null;
  fallbackRef: RefObject<HTMLButtonElement | null>;
  onOpenTask: (id: string) => void;
  onOpenChat?: (messageId: string, spaceId?: string) => void;
  onReturnToHistory?: () => void;
  onClose: () => void;
  taskOpen?: boolean;
  onTaskContextChange?: (context: { returnFocusRef: RefObject<HTMLButtonElement | null>; question?: string } | null) => void;
}

const filters = ["All", "Unread", "Pending", "Blocked", "Failed", "Merged"] as const;
type Filter = typeof filters[number];

function PendingAge({ since }: { since: number }) {
  const elapsed = useTaskClock() - since;
  const age = elapsed < 0 || !Number.isFinite(elapsed) ? formatTimestamp(since)
    : elapsed < 60_000 ? "<1m" : `${Math.floor(elapsed / 60_000)}m`;
  return <span className="inbox-pending-age tabular" title={formatTimestamp(since)}>Oldest loaded · {age}</span>;
}

function messageRow(message: InboxMessage) {
  const parsed = inboxSemantic(message.markdown);
  const review = /^(\s*(?:@\S+\s+)?)\[review-requested\]\s*/i;
  const state = message.decision
    ? message.answer ? "Answered" : message.withdrawnAtMs != null ? "Withdrawn" : "Pending"
    : parsed.semantic === "merged" ? "Merged" : parsed.semantic === "failed" ? "Failed"
    : parsed.semantic === "blocked" ? "Blocked" : review.test(message.markdown) ? "Review requested" : null;
  // A Markdown marker alone never creates an actionable decision.
  const markdown = message.decision
    ? message.markdown.replace(/^(\s*(?:@\S+\s+)?)\[(?:decision-needed|decision)\]\s*/i, "$1")
    : state === "Review requested" ? message.markdown.replace(review, "$1")
    : state ? parsed.markdown : message.markdown;
  return { message, state, markdown, preview: compactInboxPreview(markdown) || markdown.slice(0, 240) };
}

export function InboxWorkbench({ inbox, workers, tasks, connected, readOnly, pendingFirst, onPreview, focusMessageId, focusTaskId, fallbackRef, onOpenTask, onOpenChat, onReturnToHistory, onClose, taskOpen, onTaskContextChange }: Props) {
  const { messages: loaded, marker, loading, error, hasMore, load, toggleRead, decisionAction, answerMessage } = inbox;
  const contentId = useId();
  const initialFilter = useRef<Filter>(pendingFirst ? "Pending" : "All");
  const [filter, setFilter] = useState<Filter>(initialFilter.current);
  const [taskOnly, setTaskOnly] = useState(false);
  const taskFilter = taskOnly ? focusTaskId : null;
  const [selected, setSelected] = useState<string | null>(focusMessageId ?? null);
  const [open, setOpen] = useState<string | null>(focusMessageId ?? null);
  const [targetTask, setTargetTask] = useState(focusTaskId);
  const [drafts] = useState(() => new Map<string, DecisionDraft>());
  const form = useRef<HTMLFormElement>(null);
  // The list becomes inert before a lazy task dialog can capture its opener.
  const taskLink = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLElement>(null);
  const filtersRef = useRef<HTMLDivElement>(null);
  const paging = useRef<{ button: HTMLButtonElement; last: string } | null>(null);
  const titles = useMemo(() => new Map(tasks.map(task => [task.id, task.title.trim()])), [tasks]);
  const machines = useMemo(() => new Map(workers.map(worker => [worker.workerId, worker])), [workers]);
  const rows = useMemo(() => loaded.filter(m => !taskFilter || m.taskId === taskFilter).map(messageRow)
    .sort((a, b) => Number(b.state === "Pending") - Number(a.state === "Pending")), [loaded, taskFilter]);
  const counts = { All: rows.length, Unread: 0, Pending: 0, Blocked: 0, Merged: 0, Failed: 0 };
  let oldestPending = Infinity;
  for (const { state, message } of rows) {
    if (state === "Pending") oldestPending = Math.min(oldestPending, message.createdAtMs);
    if (message.readAtMs == null) counts.Unread++;
    if (state === "Pending" || state === "Blocked" || state === "Merged" || state === "Failed") counts[state]++;
  }
  // A remote read or answer should not remove the receipt being inspected.
  const visible = rows.filter(({ state, message }) => filter === "All" || message.id === open ||
    (filter === "Unread" ? message.readAtMs == null : state === filter));
  const current = visible.find(row => row.message.id === selected) ?? visible[0];
  // Leaving and reopening the same row is a new selection, even if the old
  // submission is still in flight. Never move focus for a superseded selection.
  const selectionVersion = useRef(0);
  const visibleRef = useRef(visible);
  useLayoutEffect(() => () => { selectionVersion.current += 1; },
    [current?.message.id, open, filter, taskFilter, taskOpen, focusTaskId, focusMessageId]);
  useLayoutEffect(() => { visibleRef.current = visible; }, [visible]);
  const index = visible.indexOf(current);
  const target = targetTask ? rows.find(row => row.message.taskId === targetTask) : null;
  const waitingForPending = targetTask && !!inbox.summaryByTask?.get(targetTask)?.pendingDecisionCount && target?.state !== "Pending";
  const findOlder = hasMore && !error && ((filter === "Unread" && !current && inbox.olderMatch) ||
    (filter === "Pending" && !current && !!inbox.hasPendingDecisions) ||
    (targetTask && (!target || waitingForPending)));
  const busy = !!((marker && !marker.error) || (decisionAction && !decisionAction.error));
  const canWrite = !readOnly && connected && !busy;

  const activeId = open && current?.message.id === open ? current.message.taskId : null;
  useLayoutEffect(() => {
    onPreview?.(activeId);
    return () => onPreview?.(null);
  }, [activeId, onPreview]);
  useLayoutEffect(() => {
    setTaskOnly(false);
    setTargetTask(focusTaskId);
    setFilter(focusTaskId || focusMessageId ? "All" : initialFilter.current);
    setSelected(focusMessageId ?? null);
    setOpen(focusMessageId ?? null);
  }, [focusTaskId, focusMessageId]);
  useEffect(() => {
    if (findOlder && !loading) void load(true, filter === "Unread" && !taskFilter);
  }, [findOlder, loading, filter, taskFilter, load]);
  useLayoutEffect(() => {
    if (!loaded.length) drafts.clear();
    for (const message of loaded) if (message.answer || message.withdrawnAtMs != null) drafts.delete(message.id);
  }, [loaded, drafts]);
  useLayoutEffect(() => {
    if (targetTask) {
      if (!target || targetTask !== focusTaskId || findOlder || error) return;
      setTargetTask(null);
      setSelected(target.message.id);
      setOpen(target.message.id);
    } else if (!selected && current) setSelected(current.message.id);
  }, [current, targetTask, target, focusTaskId, findOlder, selected, error]);

  // Keep the expanded row anchored across insertions and pending-to-answered reordering.
  const anchor = useRef<{ id: string; top: number } | null>(null);
  const focusNext = useRef(false);
  const quickRead = useRef<HTMLButtonElement | null>(null);
  useLayoutEffect(() => {
    const port = list.current;
    const button = port?.querySelector<HTMLButtonElement>('[data-message][aria-current="true"]');
    // In Unread, a successful quick action can remove its own focused row.
    if (quickRead.current && !quickRead.current.isConnected) {
      if (document.activeElement === document.body) focusNext.current = true;
      quickRead.current = null;
    }
    if (focusNext.current) {
      focusNext.current = false;
      (button ?? filtersRef.current?.querySelector<HTMLButtonElement>('[aria-pressed="true"]'))?.focus({ preventScroll: true });
      button?.scrollIntoView?.({ block: "nearest" });
    }
    const prior = anchor.current;
    anchor.current = null;
    const item = button?.parentElement;
    if (!port || !item || !open || current?.message.id !== open) return;
    const top = item.offsetTop;
    if (prior?.id !== open) {
      item.scrollIntoView?.({ block: item.offsetHeight > port.clientHeight ? "start" : "nearest" });
    } else if (prior.top !== top) {
      port.scrollTop += top - prior.top;
    }
    anchor.current = { id: open, top };
  }, [open, current?.message.id, visible]);
  useLayoutEffect(() => {
    const pending = paging.current;
    if (!pending || loading) return;
    paging.current = null;
    const last = loaded.findIndex(m => m.id === pending.last);
    if (last < 0 || (document.activeElement !== pending.button && (pending.button.isConnected || document.activeElement !== document.body))) return;
    const older = new Set(loaded.slice(last + 1).map(m => m.id));
    const next = visible.find(row => older.has(row.message.id));
    if (next) select(next.message.id, false, true);
    else if (!pending.button.isConnected) filtersRef.current?.querySelector<HTMLButtonElement>('[aria-pressed="true"]')?.focus();
  }, [loading, loaded]);

  const activeQuestion = current?.state === "Pending" && current.message.id === open ? current.preview : undefined;
  useEffect(() => {
    onTaskContextChange?.({ returnFocusRef: taskLink, question: activeQuestion });
    return () => onTaskContextChange?.(null);
  }, [onTaskContextChange, activeQuestion]);

  function select(id: string, expand: boolean, focus = false) {
    setTargetTask(null);
    setSelected(id);
    setOpen(expand ? id : null);
    focusNext.current = focus;
  }
  function changeFilter(next: Filter) {
    paging.current = null;
    setTargetTask(null);
    const active = filter === next ? "All" : next;
    setFilter(active);
    const keep = current && (active === "All" || (active === "Unread" ? current.message.readAtMs == null : current.state === active));
    if (!keep) {
      setOpen(null);
      setSelected(null);
      if (list.current) list.current.scrollTop = 0;
    }
  }

  return <WorkspaceDrawer label="Inbox" reader={{task: activeId, readOnly}} className="inbox-bench" fallbackRef={fallbackRef} onClose={onClose} onReturn={onReturnToHistory}
    onKeyDown={event => {
      if (taskOpen || event.defaultPrevented || event.nativeEvent.isComposing) return;
      const target = event.target as HTMLElement;
      const request = form.current;
      if (request && canWrite && !event.repeat && (target === event.currentTarget || target.closest('.inbox-item[data-open]'))) {
        if (event.key === "Enter" && isPlainKey(event) && target.matches('input[type="radio"]')) {
          event.preventDefault();
          return;
        }
        if (event.key === "Enter" && (event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey &&
            request.contains(target) && !target.closest('button[type="button"]')) {
          event.preventDefault();
          if (request.querySelector('button[type="submit"]:enabled')) request.requestSubmit();
          return;
        }
        if (isPlainKey(event) && /^[1-9]$/.test(event.key) && !target.closest('textarea, [contenteditable=true]')) {
          const choice = request.querySelectorAll<HTMLInputElement>('input[type="radio"]')[Number(event.key) - 1];
          if (choice) { event.preventDefault(); choice.focus(); choice.click(); }
          return;
        }
      }
      if (!isPlainKey(event) || !current || target.closest('input, textarea, select, [contenteditable=true]')) return;
      const key = event.key.toLowerCase();
      if (!target.matches('[data-message]') && target !== event.currentTarget && key !== "j" && key !== "k") return;
      const next = { arrowdown: index + 1, j: index + 1, arrowup: index - 1, k: index - 1, home: 0, end: visible.length - 1 }[key];
      if (next === undefined) return;
      event.preventDefault();
      const row = visible[next];
      if (row && next !== index) select(row.message.id, !!open, true);
    }}
    header={<div className="bench-nav">
      <h2>Inbox</h2>
      <span className="text-muted inbox-shared">{readOnly ? "Read only" : connected ? "Shared" : "Reconnecting…"}</span>
    </div>}>
    {focusTaskId && <div className="inbox-task-scope" role="group" aria-label="Task scope">
      <button type="button" aria-pressed={!taskOnly} onClick={() => setTaskOnly(false)}>All tasks</button>
      <button type="button" aria-pressed={taskOnly} title={titles.get(focusTaskId) || focusTaskId} onClick={() => {
        setTaskOnly(true);
        setFilter("All");
        if (current?.message.taskId !== focusTaskId) {
          setOpen(null);
          setSelected(null);
          setTargetTask(focusTaskId);
        }
      }}>Only #{focusTaskId.slice(-6)}</button>
    </div>}
    {error === "refresh" && <div className="alert alert-error" role="alert">Could not refresh Inbox.
      <button type="button" className="bench-copy" disabled={loading} onClick={() => void load()}>Retry</button>
    </div>}
    {loaded.length > 0 && <div ref={filtersRef} className="inbox-triage" role="group" aria-label="Inbox triage filters" title="Counts reflect loaded messages">
      {filters.map(name => (name === "All" || name === "Unread" || counts[name] || name === filter) ? (
        <button key={name} type="button" aria-label={name}
          aria-description={`${counts[name]} loaded ${counts[name] === 1 ? "message" : "messages"}`} aria-pressed={filter === name} onClick={() => changeFilter(name)}>
          {name} <span aria-hidden>{counts[name]}</span>
        </button>
      ) : null)}
    </div>}
    {filter === "Pending" && Number.isFinite(oldestPending) && <PendingAge since={oldestPending} />}
    <nav className="inbox-list" ref={list} aria-label="Messages" inert={taskOpen ? true : undefined}>
      {visible.map(({ message, markdown, state, preview }) => {
        const { id, taskId, senderWorkerId, createdAtMs } = message;
        const expanded = id === open;
        const title = titles.get(taskId) || taskId;
        const worker = machines.get(senderWorkerId);
        const name = worker ? workerLabel(worker) : `Worker ${senderWorkerId.slice(-5)}`;
        const unread = message.readAtMs === null;
        const decision = decisionAction?.id === id ? decisionAction : null;
        const markerError = marker?.id === id && marker.read === unread && marker.error;
        return <div key={id} className="inbox-item" data-open={expanded || undefined} data-state={state}>
          <button type="button" className="inbox-row" data-message="" data-unread={unread || undefined}
            aria-current={current?.message.id === id || undefined} aria-expanded={expanded} aria-controls={expanded ? contentId : undefined} tabIndex={current?.message.id === id ? 0 : -1}
            aria-label={`${unread ? "Unread · " : ""}${state ?? "Notice"} · ${name} · ${preview} · ${title}`}
            onClick={() => select(id, !expanded, expanded)}>
            <span className="inbox-byline">
              <span className="inbox-state">{state ?? "Notice"}</span>
              <WorkerMark id={senderWorkerId} label={name} osFamily={worker && workerOsFamily(worker)} />
              <span className="truncate" title={senderWorkerId}>{name}</span>
              <time className="tabular" title={formatTimestamp(createdAtMs)}>{formatCompactDateTime(createdAtMs)}</time>
              {expanded ? <ChevronUp size={14} aria-hidden /> : <ChevronRight size={14} className="text-muted" aria-hidden />}
            </span>
            {!expanded && <span className="inbox-preview"><span className="inbox-task-short">#{taskId.slice(-6)}</span> {preview}</span>}
          </button>
          {!expanded && !readOnly && connected && (
            <button
              type="button"
              className="icon-button inbox-quick-read"
              aria-disabled={busy || undefined}
              aria-busy={marker?.id === id && !marker.error || undefined}
              aria-label={unread ? "Quick mark as read" : "Quick mark as unread"}
              title={`${unread ? "Mark as read" : "Mark as unread"} for all operators`}
              onClick={event => {
                if (!canWrite) return;
                if (filter === "Unread") quickRead.current = event.currentTarget;
                void toggleRead(message);
              }}
            >
              {unread ? <MailOpen size={14} aria-hidden /> : <Mail size={14} aria-hidden />}
            </button>
          )}
          {markerError && <p className="inbox-marker-error alert alert-error" role="alert">{markerError}
            <button type="button" className="bench-copy" disabled={!canWrite} onClick={() => void toggleRead(message)}>Retry</button>
          </p>}
          {expanded && <article id={contentId} className="inbox-content" aria-label="Message content">
            <MarkdownText compactGitHubLinks markdown={markdown} />
            <div className="inbox-source">
              <button ref={taskLink} type="button" className="inbox-task" aria-label={`Open task ${title}`} title={taskId} onClick={() => onOpenTask(taskId)}>
                <span><b>#{taskId.slice(-6)}</b> {title} <ArrowUpRight size={13} aria-hidden /></span>
              </button>
              {onOpenChat && (
                <button
                  type="button"
                  className="icon-button"
                  aria-label="Open in Space Chat"
                  title="Open in Space Chat"
                  onClick={() => onOpenChat(id, tasks.find(t => t.id === taskId)?.spaceId)}
                >
                  <MessageSquare size={14} aria-hidden />
                </button>
              )}
              <Popover label="Message details" className="inbox-details" trigger={
                <button type="button" className="icon-button" aria-label="Message details"><Info size={14} /></button>
              }>
                <strong>{title}</strong>
                <dl className="context-values">
                  <div><dt>Task</dt><dd className="mono">{taskId}</dd></div>
                  <div><dt>Worker</dt><dd>{name}</dd></div>
                  <div><dt>Worker ID</dt><dd className="mono">{senderWorkerId}</dd></div>
                  <div><dt>Sent</dt><dd>{formatTimestamp(createdAtMs)}</dd></div>
                  <div><dt>Shared status</dt><dd>{message.readAtMs === null ? "Unread" : `Read ${formatTimestamp(message.readAtMs)}`}</dd></div>
                </dl>
              </Popover>
              <button type="button" className="icon-button" disabled={!canWrite} aria-busy={marker?.id === id && !marker.error || undefined}
                aria-label={unread ? "Mark as read" : "Mark as unread"} title={`${unread ? "Mark as read" : "Mark as unread"} for all operators`}
                onClick={() => void toggleRead(message)}>{unread ? <MailOpen size={15} /> : <Mail size={15} />}</button>
            </div>
            {message.decision && (
              readOnly && !message.answer && message.withdrawnAtMs == null ? (
                <div className="inbox-decision-receipt" role="status">
                  <span className="inbox-decision-meta">Pending decision · read-only session</span>
                  <p className="text-muted">Sign in with a writable admin session to answer this decision.</p>
                </div>
              ) : (
                <InboxDecision message={message} form={form} drafts={drafts} disabled={!canWrite || !answerMessage}
                  submitting={decision?.kind === "answer" && !decision.error} error={decision?.error}
                  onAnswer={payload => {
                    if (!answerMessage) return;
                    const version = selectionVersion.current;
                    void answerMessage(message, payload).then(success => {
                      // In Pending, advancing would immediately filter out the submitted receipt.
                      if (!success || version !== selectionVersion.current || filter === "Pending") return;
                      const next = visibleRef.current.find(row => row.state === "Pending" && row.message.id !== id);
                      if (next) select(next.message.id, true, true);
                    });
                  }} />
              )
            )}
          </article>}
        </div>;
      })}
      {!current && error !== "refresh" && (loading && !findOlder ? (
        <InboxListSkeleton />
      ) : (
        <p className="inbox-empty" role="status">
          {findOlder ? filter === "Unread" ? "Finding unread messages…" : "Finding messages…"
            : filter === "Unread" ? hasMore ? "No unread messages here" : "No unread messages"
            : filter === "Pending" ? "No pending decisions here"
            : filter !== "All" || taskFilter ? "No matching messages here" : "No messages yet"}
        </p>
      ))}
      {error === "more" && <p role="alert" className="text-muted">Could not load older messages.</p>}
      {hasMore && !findOlder && <button type="button" className="inbox-more" aria-disabled={loading || undefined}
        onClick={event => {
          if (loading || !loaded.length) return;
          paging.current = { button: event.currentTarget, last: loaded.at(-1)!.id };
          void load(true);
        }}>{loading ? "Loading…" : error === "more" ? "Retry" : "Load older messages"}</button>}
    </nav>
  </WorkspaceDrawer>;
}
