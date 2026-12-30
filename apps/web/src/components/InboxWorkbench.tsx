import "./inbox.css";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { ArrowUpRight, Info, MessageSquare } from "lucide-react";
import type { InboxMessage, SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { formatCompactDateTime, formatTimestamp } from "../format";
import { compactInboxPreview, inboxSemantic } from "../model/triage";
import { workerOsFamily } from "../model/workerInventory";
import { workerLabel } from "../model/workerPresence";
import { useTaskClock } from "../state/TaskClockContext";
import type { useInbox } from "../state/useInbox";
import { Button } from "../shared/ui/Button";
import { FilterResults, type FilterSwitch } from "../shared/ui/FilterResults";
import { SelectionLine } from "../shared/ui/SelectionLine";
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

const filters = ["All", "Pending", "Notices", "History", "Unread"] as const;
type Filter = typeof filters[number];

const labels = { All: "All", Unread: "Shared Unread", Pending: "Pending Decisions", Notices: "Notices", History: "History" };

const emptyLabels: Record<Filter, string> = {
  All: "No messages", Pending: "No pending decisions", Notices: "No notices",
  History: "No answered or withdrawn decisions", Unread: "No unread messages",
};

function InboxEmpty({ filter, taskId, partial, recover }: {
  filter: Filter; taskId?: string | null; partial: boolean; recover: () => void;
}) {
  return <div className="inbox-empty">
    <svg aria-hidden="true" width="154" height="98" viewBox="0 0 154 98" fill="none"
      stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round">
      {filter === "History" ? <path d="M51 41a27 27 0 1 1 2 22M51 29v12h12M78 33v17l12 7" /> : <>
        <path d="M37 54l13-24q2-4 7-4h40q5 0 7 4l13 24v15q0 5-5 5H42q-5 0-5-5z" />
        <path d="M37 54h24l5 8h22l5-8h24M58 36h38M53 45h48" />
      </>}
    </svg>
    <div role="status">
      <strong>{emptyLabels[filter]}</strong>
      <span>{partial ? "Loaded messages only" : "Shared Inbox"}{taskId ? ` · Task #${taskId.slice(-6)}` : " · All tasks"}</span>
    </div>
    <Button size="sm" onClick={recover}>{taskId || filter !== "All" ? "Show all messages" : "Refresh Inbox"}</Button>
  </div>;
}

function MessageBody({ markdown }: { markdown: string }) {
  const [expanded, setExpanded] = useState(false);
  const characters = useMemo(() => markdown.length > 500 ? Array.from(markdown) : null, [markdown]);
  const long = characters && characters.length > 500;
  return <>
    {long && !expanded
      ? <p className="inbox-excerpt">{characters.slice(0, 500).join("")}…</p>
      : <MarkdownText compactGitHubLinks markdown={markdown} />}
    {long && <button type="button" className="inbox-expand" aria-expanded={expanded}
      onClick={() => setExpanded(!expanded)}>{expanded ? "Show less" : "Show more"}</button>}
  </>;
}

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
  const group: Filter = !message.decision ? "Notices" : state === "Pending" ? "Pending" : "History";
  return { message, state, group, markdown, preview: compactInboxPreview(markdown) || markdown.slice(0, 240) };
}

export function InboxWorkbench({ inbox, workers, tasks, connected, readOnly, pendingFirst, onPreview, focusMessageId, focusTaskId, fallbackRef, onOpenTask, onOpenChat, onReturnToHistory, onClose, taskOpen, onTaskContextChange }: Props) {
  const { messages: loaded, marker, loading, error, hasMore, load, toggleRead, decisionAction, answerMessage } = inbox;
  const initialFilter = useRef<Filter>(pendingFirst ? "Pending" : "All");
  const [filter, setFilter] = useState<Filter>(initialFilter.current);
  const [taskOnly, setTaskOnly] = useState(false);
  const taskFilter = taskOnly ? focusTaskId : null;
  const [selected, setSelected] = useState<string | null>(focusMessageId ?? null);
  const [open, setOpen] = useState<string | null>(focusMessageId ?? null);
  const [targetTask, setTargetTask] = useState(focusTaskId);
  const [drafts] = useState(() => new Map<string, DecisionDraft>());
  // The list becomes inert before a lazy task dialog can capture its opener.
  const taskLink = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLElement>(null);
  const switchMotion = useRef<FilterSwitch>(null);
  const filtersRef = useRef<HTMLDivElement>(null);
  const paging = useRef<{ button: HTMLButtonElement; last: string } | null>(null);
  const titles = useMemo(() => new Map(tasks.map(task => [task.id, task.title.trim()])), [tasks]);
  const machines = useMemo(() => new Map(workers.map(worker => [worker.workerId, worker])), [workers]);
  const rows = useMemo(() => loaded.filter(m => !taskFilter || m.taskId === taskFilter).map(messageRow)
    .sort((a, b) => Number(b.state === "Pending") - Number(a.state === "Pending")), [loaded, taskFilter]);
  const counts = { All: rows.length, Unread: 0, Pending: 0, Notices: 0, History: 0 };
  let oldestPending = Infinity;
  for (const { state, message, group } of rows) {
    if (state === "Pending") oldestPending = Math.min(oldestPending, message.createdAtMs);
    if (message.readAtMs == null) counts.Unread++;
    counts[group]++;
  }
  // A remote read or answer should not remove the receipt being inspected.
  const visible = rows.filter(({ group, message }) => filter === "All" || message.id === open ||
    (filter === "Unread" ? message.readAtMs == null : group === filter));
  const current = visible.find(row => row.message.id === selected) ?? visible[0];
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
    if (connected && findOlder && !loading) void load(true, filter === "Unread" && !taskFilter);
  }, [connected, findOlder, loading, filter, taskFilter, load]);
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

  // Keep the active row anchored across insertions and pending-to-answered reordering.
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
      // A pointer press inside a tall message must not scroll its control away before click.
      if (!item.querySelector(".inbox-content :focus")) {
        item.scrollIntoView?.({ block: item.offsetHeight > port.clientHeight ? "start" : "nearest" });
      }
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

  const select = useCallback((id: string, activate: boolean, focus = false) => {
    setTargetTask(null);
    setSelected(id);
    setOpen(activate ? id : null);
    focusNext.current = focus;
  }, []);
  const taskSpaceById = useMemo(() => new Map(tasks.map((t) => [t.id, t.spaceId])), [tasks]);
  const handleQuickRead = useCallback((message: InboxMessage, button: HTMLButtonElement) => {
    if (!canWrite) return;
    if (filter === "Unread") {
      quickRead.current = button;
      setOpen(null);
    }
    void toggleRead(message);
  }, [canWrite, filter, toggleRead]);
  const handleRetryRead = useCallback((message: InboxMessage) => {
    if (!canWrite) return;
    void toggleRead(message);
  }, [canWrite, toggleRead]);
  const handleAnswer = useCallback((message: InboxMessage, payload: Parameters<NonNullable<InboxProp["answerMessage"]>>[1]) => {
    if (!canWrite || !answerMessage) return;
    select(message.id, true);
    void answerMessage(message, payload);
  }, [canWrite, answerMessage, select]);
  const handleOpenTaskLink = useCallback((id: string, taskId: string, button: HTMLButtonElement) => {
    taskLink.current = button;
    select(id, true);
    onOpenTask(taskId);
  }, [select, onOpenTask]);
  function changeFilter(next: Filter) {
    paging.current = null;
    setTargetTask(null);
    const active = filter === next ? "All" : next;
    // Toggling off the last filter can scroll its button out of the rail.
    if (active !== next) filtersRef.current?.querySelector("button")?.focus({ preventScroll: true });
    setFilter(active);
    const keep = current && (active === "All" || (active === "Unread" ? current.message.readAtMs == null : current.group === active));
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
      const item = target === event.currentTarget
        ? list.current?.querySelector(".inbox-item[data-open]")
        : target.closest(".inbox-item");
      const request = item?.querySelector<HTMLFormElement>("form");
      if (request && canWrite && !event.repeat) {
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
      <button type="button" className="bench-copy" disabled={loading || !connected} onClick={() => void load()}>Retry</button>
    </div>}
    {loaded.length > 0 && <div ref={filtersRef} className="inbox-triage" role="group" aria-label="Inbox triage filters" title="Counts reflect loaded messages">
      <SelectionLine value={filter} />
      {filters.map(name => (
        <button key={name} type="button" aria-label={labels[name]}
          aria-description={`${counts[name]} loaded ${counts[name] === 1 ? "message" : "messages"}`} aria-pressed={filter === name} onClick={event => { switchMotion.current?.(event.detail); changeFilter(name); }}>
          <span className="control-content">{labels[name]} <span aria-hidden>{counts[name]}</span></span>
        </button>
      ))}
      {hasMore && <span className="inbox-shared text-muted">Loaded only</span>}
    </div>}
    {filter === "Pending" && Number.isFinite(oldestPending) && <PendingAge since={oldestPending} />}
    <nav className="inbox-list" ref={list} aria-label="Messages" inert={taskOpen ? true : undefined}>
      <FilterResults ref={switchMotion} scroll={list} empty={!current}
        ready={connected && inbox.ready !== false && !error && !findOlder && !loading && !taskOpen}>
        {visible.map(({ message, markdown, state, preview }) => {
          const { id, taskId, senderWorkerId } = message;
          const active = id === open;
          const isCurrent = current?.message.id === id;
          const title = titles.get(taskId) || taskId;
          const worker = machines.get(senderWorkerId);
          const unread = message.readAtMs === null;
          const decision = decisionAction?.id === id ? decisionAction : null;
          const marking = marker?.id === id && !marker.error;
          const markerError = marker?.id === id && marker.read === unread && marker.error;
          return (
            <InboxItemRow
              key={id}
              message={message}
              markdown={markdown}
              state={state}
              preview={preview}
              active={active}
              isCurrent={isCurrent}
              title={title}
              worker={worker}
              spaceId={taskSpaceById.get(taskId)}
              readOnly={readOnly}
              connected={connected}
              busy={busy}
              canWrite={canWrite}
              hasAnswerMessage={Boolean(answerMessage)}
              decision={decision}
              marking={marking}
              markerError={markerError}
              drafts={drafts}
              onSelect={select}
              onOpenTaskLink={handleOpenTaskLink}
              onOpenChat={onOpenChat}
              onQuickRead={handleQuickRead}
              onRetryRead={handleRetryRead}
              onAnswer={handleAnswer}
            />
          );
        })}
        {!current && !error && (!connected ? (
          <p className="inbox-empty" role="status">Waiting for the Hub to reconnect.</p>
        ) : findOlder ? (
          <p className="inbox-empty" role="status">{filter === "Unread" ? "Finding unread messages…" : "Finding messages…"}</p>
        ) : loading || inbox.ready === false ? <InboxListSkeleton /> : (
          <InboxEmpty filter={filter} taskId={taskFilter} partial={hasMore} recover={() => {
            if (!taskFilter && filter === "All") {
              list.current?.closest<HTMLElement>('[role="dialog"]')?.focus();
              void load();
            } else {
              setTaskOnly(false);
              changeFilter("All");
              filtersRef.current?.querySelector("button")?.focus();
            }
          }} />
        ))}
      </FilterResults>
      {error === "more" && <p role="alert" className="text-muted">Could not load older messages.</p>}
      {hasMore && !findOlder && <button type="button" className="inbox-more" disabled={!connected} aria-disabled={loading || undefined}
        onClick={event => {
          if (loading || !connected) return;
          if (loaded.length) paging.current = { button: event.currentTarget, last: loaded.at(-1)!.id };
          void load(true);
        }}>{loading ? "Loading…" : error === "more" ? "Retry" : "Load older messages"}</button>}
    </nav>
  </WorkspaceDrawer>;
}

const InboxItemRow = memo(function InboxItemRow({
  message,
  markdown,
  state,
  preview,
  active,
  isCurrent,
  title,
  worker,
  spaceId,
  readOnly,
  connected,
  busy,
  canWrite,
  hasAnswerMessage,
  decision,
  marking,
  markerError,
  drafts,
  onSelect,
  onOpenTaskLink,
  onOpenChat,
  onQuickRead,
  onRetryRead,
  onAnswer,
}: {
  message: InboxMessage;
  markdown: string;
  state: string | null;
  preview: string;
  active: boolean;
  isCurrent: boolean;
  title: string;
  worker: WorkerRecord | undefined;
  spaceId: string | undefined;
  readOnly?: boolean;
  connected: boolean;
  busy: boolean;
  canWrite: boolean;
  hasAnswerMessage: boolean;
  decision: InboxProp["decisionAction"] | null;
  marking: boolean;
  markerError: string | false | undefined;
  drafts: Map<string, DecisionDraft>;
  onSelect: (id: string, activate: boolean, focus?: boolean) => void;
  onOpenTaskLink: (id: string, taskId: string, button: HTMLButtonElement) => void;
  onOpenChat?: (messageId: string, spaceId?: string) => void;
  onQuickRead: (message: InboxMessage, button: HTMLButtonElement) => void;
  onRetryRead: (message: InboxMessage) => void;
  onAnswer: (message: InboxMessage, payload: Parameters<NonNullable<InboxProp["answerMessage"]>>[1]) => void;
}) {
  const { id, taskId, senderWorkerId, createdAtMs } = message;
  const name = worker ? workerLabel(worker) : `Worker ${senderWorkerId.slice(-5)}`;
  const unread = message.readAtMs === null;
  return (
    <div
      className="inbox-item"
      data-open={active || undefined}
      data-state={state}
      onFocus={event => {
        if (!active && event.target.closest(".inbox-content")) onSelect(id, true);
      }}
    >
      <button
        type="button"
        className="inbox-row"
        data-message=""
        data-unread={unread || undefined}
        aria-current={isCurrent || undefined}
        tabIndex={isCurrent ? 0 : -1}
        aria-label={`${unread ? "Unread · " : ""}${state ?? "Notice"} · ${name} · ${preview} · ${title}`}
        onClick={() => onSelect(id, !active, active)}
      >
        <span className="inbox-byline">
          <span className="inbox-state">{state ?? "Notice"}</span>
          <WorkerMark id={senderWorkerId} label={name} osFamily={worker && workerOsFamily(worker)} />
          <span className="truncate" title={senderWorkerId}>{name}</span>
          <time className="tabular" title={formatTimestamp(createdAtMs)}>{formatCompactDateTime(createdAtMs)}</time>
        </span>
      </button>
      <article className="inbox-content" aria-label="Message content">
        <div className="inbox-source">
          <button
            type="button"
            className="inbox-task"
            aria-label={`Open task ${title}`}
            title={taskId}
            onClick={event => onOpenTaskLink(id, taskId, event.currentTarget)}
          >
            <span><b>#{taskId.slice(-6)}</b> {title}</span><ArrowUpRight size={13} aria-hidden />
          </button>
          {onOpenChat && (
            <button
              type="button"
              className="icon-button"
              aria-label="Open in Space Chat"
              title="Open in Space Chat"
              onClick={() => onOpenChat(id, spaceId)}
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
        </div>
        <MessageBody markdown={markdown} />
        {!readOnly && (
          <button
            type="button"
            className="inbox-quick-read"
            disabled={!connected}
            aria-disabled={busy || undefined}
            aria-busy={marking || undefined}
            onClick={event => onQuickRead(message, event.currentTarget)}
          >
            {marking ? "Updating shared status…" : unread ? "Mark read for all" : "Mark unread for all"}
          </button>
        )}
        {markerError && (
          <p className="inbox-marker-error alert alert-error" role="alert">
            {markerError}
            <button type="button" className="bench-copy" disabled={!canWrite} onClick={() => onRetryRead(message)}>
              Retry
            </button>
          </p>
        )}
        {message.decision && (
          readOnly && !message.answer && message.withdrawnAtMs == null ? (
            <div className="inbox-decision-receipt" role="status">
              <span className="inbox-decision-meta">Pending decision · read-only session</span>
              <p className="text-muted">Sign in with a writable admin session to answer this decision.</p>
            </div>
          ) : (
            <InboxDecision
              message={message}
              title={title}
              drafts={drafts}
              disabled={!canWrite || !hasAnswerMessage}
              submitting={decision?.kind === "answer" && !decision.error}
              error={decision?.error}
              onAnswer={payload => onAnswer(message, payload)}
            />
          )
        )}
      </article>
    </div>
  );
});
