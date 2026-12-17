import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { ArrowLeft, ArrowUpRight, ChevronDown, ListFilter, Mail, MailOpen } from "lucide-react";
import type { SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { formatCompactDateTime, formatTimestamp } from "../format";
import { markdownParagraphs } from "../model/triage";
import { workerOsFamily } from "../model/workerInventory";
import { workerLabel } from "../model/workerPresence";
import type { useInbox } from "../state/useInbox";
import { Popover } from "../shared/ui/Popover";
import { isPlainKey } from "../shared/ui/isPlainKey";
import { WorkbenchShell } from "./WorkbenchShell";
import { TrailAnt } from "./TrailAnt";
import { WorkerMark } from "./workers/WorkerMark";
import { useReportPosition } from "./taskDetail/useReportPosition";
import { MarkdownText } from "./taskDetail/MarkdownText";

interface Props {
  inbox: ReturnType<typeof useInbox>;
  workers: readonly WorkerRecord[];
  tasks: readonly SnapshotTaskSummary[];
  connected: boolean;
  fallbackRef: RefObject<HTMLButtonElement | null>;
  onOpenTask: (id: string) => void;
  onClose: () => void;
  children?: ReactNode;
}

export function InboxWorkbench({ inbox, workers, tasks, connected, fallbackRef, onOpenTask, onClose, children }: Props) {
  const { messages: loaded, marker, loading, error, hasMore, load, toggleRead } = inbox;
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [reading, setReading] = useState(false);
  const split = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLElement>(null);
  const reader = useRef<HTMLDivElement>(null);
  const returning = useRef(false);
  const filter = useRef<HTMLButtonElement>(null);
  const paging = useRef<{ button: HTMLButtonElement; last: string } | null>(null);
  // Never replace a message under the reader when its shared marker changes.
  const messages = useMemo(() => unreadOnly
    ? loaded.filter(message => message.readAtMs === null || message.id === selected)
    : loaded, [loaded, unreadOnly, selected]);
  const current = messages.find(message => message.id === selected) ?? messages[0];
  const index = messages.indexOf(current);
  // A confirmed unread marker can be beyond the current page. Only advance
  // on an empty filtered view, never underneath a pinned message.
  const findUnread = unreadOnly && !current && hasMore && inbox.olderMatch && !error;
  useEffect(() => {
    if (findUnread && !loading) void load(true, true);
  }, [findUnread, loading, load]);
  const titles = useMemo(() => new Map(tasks.map(task => [task.id, task.title.trim()])), [tasks]);
  const taskTitle = (id: string) => titles.get(id) || id;
  useReportPosition(split, ".inbox-content", undefined, current?.id);
  const machines = useMemo(() => new Map(workers.map(worker => [worker.workerId, worker])), [workers]);
  function attribution(id: string) {
    const worker = machines.get(id);
    const name = worker ? workerLabel(worker) : `Worker ${id.slice(-5)}`;
    return <>
      <WorkerMark id={id} label={name} osFamily={worker && workerOsFamily(worker)} />
      <span className="truncate" title={id}>{name}</span>
    </>;
  }
  const previews = useMemo(() => messages.map(message => {
    const [heading, body] = markdownParagraphs(message.markdown);
    return [heading, body].filter(Boolean).join(" · ").slice(0, 240);
  }), [messages]);
  const busy = marker !== null && !marker.error;
  const unread = current?.readAtMs === null;
  const markerError = current && marker?.id === current.id && marker.read === unread ? marker.error : null;

  function nextUnread() {
    return messages[index + 1]?.id ?? messages[index - 1]?.id ?? null;
  }
  // A slow write or a remote change may arrive after Back. A hidden mobile
  // reader must not keep a read row pinned in the visible unread list.
  useLayoutEffect(() => {
    if (reading || !unreadOnly || !current || unread || !reader.current ||
        getComputedStyle(reader.current).visibility !== "hidden") return;
    returning.current = !!list.current?.contains(document.activeElement);
    setSelected(nextUnread());
  }, [current, reading, unreadOnly, unread, messages, index]);

  // Pin the first choice before a newer message arrives.
  useLayoutEffect(() => {
    if (current && current.id !== selected && (!unreadOnly || unread)) setSelected(current.id);
  }, [current, selected, unreadOnly, unread]);
  useLayoutEffect(() => {
    const pending = paging.current;
    if (!pending || loading) return;
    paging.current = null;
    const last = loaded.findIndex(m => m.id === pending.last);
    const firstNew = loaded.slice(last + 1).find(message => !unreadOnly || message.readAtMs === null);
    if (last < 0 || !firstNew) return;
    if (document.activeElement !== pending.button && (pending.button.isConnected || document.activeElement !== document.body)) return;
    if (!list.current || getComputedStyle(list.current).visibility === "hidden") return;
    const next = list.current.querySelectorAll<HTMLButtonElement>("button[data-message]")[messages.indexOf(firstNew)];
    if (next) setSelected(firstNew.id);
    next?.focus({ preventScroll: true });
    next?.scrollIntoView?.({ block: "nearest" });
  }, [loading, loaded, messages, unreadOnly]);
  function select(id: string) {
    setSelected(id);
    setReading(true);
  }
  useLayoutEffect(() => {
    const row = list.current?.querySelector<HTMLElement>('[aria-current="true"]');
    if (returning.current) {
      returning.current = false;
      (row ?? filter.current)?.focus();
      return;
    }
    if (!list.current) return;
    if (getComputedStyle(list.current).visibility !== "hidden") row?.scrollIntoView?.({ block: "nearest" });
    else if (reading) reader.current?.focus({ preventScroll: true });
  }, [reading, selected, unreadOnly]);

  const more = hasMore && <button type="button" className="inbox-more" aria-disabled={loading || undefined}
    onClick={event => {
      if (loading || !loaded.length) return;
      paging.current = { button: event.currentTarget, last: loaded.at(-1)!.id };
      void load(true);
    }}>{loading && paging.current ? "Loading…" : error === "more" ? "Retry" : "Load older messages"}</button>;

  return (
    <WorkbenchShell label="Inbox" className="inbox-bench" fallbackRef={fallbackRef} onClose={onClose}
      onStep={children ? undefined : delta => {
        const next = messages[index + delta];
        if (next) select(next.id);
      }}
      actions={loaded.length > 0 && <button type="button" ref={filter} className="inbox-filter" aria-pressed={unreadOnly}
        title={unreadOnly ? "Show all messages" : "Show unread messages"} onClick={() => {
          paging.current = null;
          const keep = unreadOnly || unread;
          if (!keep) {
            setSelected(null);
            setReading(false);
            if (list.current) list.current.scrollTop = 0;
          }
          setUnreadOnly(!unreadOnly);
        }}><ListFilter size={14} aria-hidden />Unread</button>}
      header={<div className="bench-nav">
        <button type="button" className="inbox-back" hidden={!reading} aria-label="Back to messages" onClick={event => {
          // Move focus inside the modal before hiding the compact back button.
          event.currentTarget.closest<HTMLElement>(".bench")?.focus({ preventScroll: true });
          if (unreadOnly && !unread) setSelected(nextUnread());
          returning.current = true;
          setReading(false);
        }}><ArrowLeft size={16} aria-hidden /></button>
        <h2>Inbox</h2>
        <span className="text-muted inbox-shared">{connected ? "Shared" : "Reconnecting…"}</span>
      </div>}
    >
      {error === "refresh" && <div className="alert alert-error" role="alert">Could not refresh Inbox.
        <button type="button" className="bench-copy" disabled={loading} onClick={() => void load()}>Retry</button>
      </div>}
      {!current ? (
        error !== "refresh" && <div className="inbox-empty" role="status">
          {!loading && !findUnread && <div className="inbox-illustration" aria-hidden>
            <TrailAnt /><TrailAnt /><Mail size={42} strokeWidth={1.2} />
          </div>}
          {findUnread ? "Finding unread messages…" : loading ? (paging.current ? null : "Loading messages…") : error === "more" ? "Could not load older messages."
            : unreadOnly ? hasMore ? "No unread messages here" : "No unread messages" : "No messages yet"}
          {!findUnread && more}
        </div>
      ) : (
        <div ref={split} className="inbox-split" data-reading={reading || undefined}>
          <nav className="inbox-list" ref={list} aria-label="Messages" onKeyDown={event => {
            if (!isPlainKey(event)) return;
            const key = event.key.toLowerCase();
            const rows = Array.from(event.currentTarget.querySelectorAll("button"));
            const position = rows.indexOf(event.target as HTMLButtonElement);
            const next = {
              arrowdown: position + 1, j: position + 1, arrowup: position - 1, k: position - 1,
              home: 0, end: messages.length - 1,
            }[key];
            if (next === undefined) return;
            event.preventDefault();
            rows[next]?.focus();
            if (messages[next]) setSelected(messages[next].id);
          }}>
            {messages.map((message, i) => {
              const title = taskTitle(message.taskId);
              return <button type="button" data-message="" key={message.id} aria-current={message.id === current.id || undefined}
                tabIndex={message.id === current.id ? 0 : -1}
                data-unread={message.readAtMs === null || undefined} onClick={() => select(message.id)}>
                <span className="inbox-sender truncate" title={title}>{title}</span>
                <time className="tabular" title={formatTimestamp(message.createdAtMs)}>{formatCompactDateTime(message.createdAtMs)}</time>
                <span className="inbox-byline">
                  {attribution(message.senderWorkerId)}
                  {unreadOnly && message.readAtMs !== null && <span>Read</span>}
                </span>
                <span className="inbox-preview">{message.readAtMs === null && <span className="visually-hidden">Unread · </span>}{previews[i]}</span>
              </button>;
            })}
            {error === "more" && <p role="alert" className="text-muted">Could not load older messages.</p>}
            {more}
          </nav>
          <article key={current.id} className="inbox-reader" aria-label="Message">
            <header>
              <button type="button" className="inbox-task" title={current.taskId}
                aria-label={`Open task ${taskTitle(current.taskId)}`} onClick={() => onOpenTask(current.taskId)}>
                <span className="truncate">{taskTitle(current.taskId)}</span>
                <ArrowUpRight size={15} aria-hidden />
              </button>
              <Popover className="inbox-details" label="Message details" trigger={
                <button className="inbox-identity" type="button">
                  {attribution(current.senderWorkerId)}
                  <ChevronDown size={13} aria-hidden />
                  <time className="tabular">{formatCompactDateTime(current.createdAtMs)}</time>
                </button>
              }>
                <strong>{taskTitle(current.taskId)}</strong>
                <dl className="context-values">
                  <div><dt>Task</dt><dd className="mono">{current.taskId}</dd></div>
                  {machines.get(current.senderWorkerId)?.name?.trim() && (
                    <div><dt>Worker</dt><dd>{machines.get(current.senderWorkerId)?.name}</dd></div>
                  )}
                  <div><dt>Worker ID</dt><dd className="mono">{current.senderWorkerId}</dd></div>
                  <div><dt>Sent</dt><dd>{formatTimestamp(current.createdAtMs)}</dd></div>
                  <div><dt>Shared status</dt><dd>{current.readAtMs === null ? "Unread" : `Read ${formatTimestamp(current.readAtMs)}`}</dd></div>
                </dl>
              </Popover>
              <button type="button" className="bench-copy" aria-disabled={!connected || busy || undefined}
                aria-busy={busy && marker.id === current.id || undefined}
                title="Changes the read status for all operators" onClick={() => {
                  if (connected && !busy) void toggleRead(current);
                }}>
                {unread ? <MailOpen size={15} aria-hidden /> : <Mail size={15} aria-hidden />}
                {busy && marker.id === current.id ? "Saving…" : unread ? "Mark as read" : "Mark as unread"}
              </button>
            </header>
            {markerError && <p className="alert alert-error" role="alert">{markerError}
              <button type="button" className="bench-copy" disabled={!connected} onClick={() => void toggleRead(current)}>Retry</button>
            </p>}
            <div ref={reader} tabIndex={0} className="inbox-content" role="region" aria-label="Message content"
              onKeyDown={event => {
                if (event.key === "ArrowUp" || event.key === "ArrowDown") event.stopPropagation();
              }}>
              <MarkdownText markdown={current.markdown} />
            </div>
          </article>
        </div>
      )}
      {children}
    </WorkbenchShell>
  );
}
