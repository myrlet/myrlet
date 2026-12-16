import { useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { ArrowLeft, ArrowUpRight, Mail, MailOpen } from "lucide-react";
import type { WorkerRecord } from "../api/types";
import { formatCompactDateTime, formatTimestamp } from "../format";
import { markdownParagraphs } from "../model/triage";
import { workerLabel } from "../model/workerPresence";
import type { useInbox } from "../state/useInbox";
import { isPlainKey } from "../shared/ui/isPlainKey";
import { WorkbenchShell } from "./WorkbenchShell";
import { TrailAnt } from "./TrailAnt";
import { WorkerMark } from "./workers/WorkerMark";
import { MarkdownText } from "./taskDetail/MarkdownText";

interface Props {
  inbox: ReturnType<typeof useInbox>;
  workers: readonly WorkerRecord[];
  connected: boolean;
  fallbackRef: RefObject<HTMLButtonElement | null>;
  onOpenTask: (id: string) => void;
  onClose: () => void;
  children?: ReactNode;
}

export function InboxWorkbench({ inbox, workers, connected, fallbackRef, onOpenTask, onClose, children }: Props) {
  const { messages, marker, loading, error, hasMore, load, toggleRead } = inbox;
  const [selected, setSelected] = useState<string | null>(null);
  const [reading, setReading] = useState(false);
  const list = useRef<HTMLElement>(null);
  const reader = useRef<HTMLElement>(null);
  const paging = useRef<{ button: HTMLButtonElement; last: string } | null>(null);
  const current = messages.find(message => message.id === selected) ?? messages[0];
  const index = messages.indexOf(current);
  const sender = (id: string) => workerLabel(workers.find(worker => worker.workerId === id)) || `Worker ${id.slice(-5)}`;
  const busy = marker !== null && !marker.error;
  const unread = current?.readAtMs === null;
  const markerError = current && marker?.id === current.id && marker.read === unread ? marker.error : null;

  // Pin the first choice before a newer message arrives. Only an explicit
  // navigation changes the reader or scrolls the list to another message.
  useLayoutEffect(() => {
    if (current && current.id !== selected) setSelected(current.id);
  }, [current, selected]);
  useLayoutEffect(() => {
    const pending = paging.current;
    if (!pending || loading) return;
    paging.current = null;
    const last = messages.findIndex(m => m.id === pending.last);
    if (last < 0 || !messages[last + 1]) return;
    if (document.activeElement !== pending.button && (pending.button.isConnected || document.activeElement !== document.body)) return;
    const next = list.current?.querySelectorAll<HTMLButtonElement>("button[data-message]")[last + 1];
    next?.focus({ preventScroll: true });
    next?.scrollIntoView?.({ block: "nearest" });
  }, [loading, messages]);
  function select(id: string) {
    setSelected(id);
    setReading(true);
  }
  useLayoutEffect(() => {
    if (!reading) return;
    const row = list.current?.querySelector<HTMLElement>('[aria-current="true"]');
    if (list.current && getComputedStyle(list.current).visibility !== "hidden") row?.scrollIntoView?.({ block: "nearest" });
    else reader.current?.focus({ preventScroll: true });
  }, [reading, selected]);

  return (
    <WorkbenchShell label="Inbox" className="inbox-bench" fallbackRef={fallbackRef} onClose={onClose}
      onStep={children ? undefined : delta => {
        const next = messages[index + delta];
        if (next) select(next.id);
      }}
      header={<div className="bench-nav">
        {reading && <button type="button" className="inbox-back" aria-label="Back to messages" onClick={() => {
          setReading(false);
          requestAnimationFrame(() => list.current?.querySelector<HTMLElement>('[aria-current="true"]')?.focus());
        }}><ArrowLeft size={16} aria-hidden /></button>}
        <h2>Inbox</h2>
        <span className="text-muted">{connected ? "Shared" : "Reconnecting…"}</span>
      </div>}
    >
      {error === "refresh" && <div className="alert alert-error" role="alert">Could not refresh Inbox.
        <button type="button" className="bench-copy" disabled={loading} onClick={() => void load()}>Retry</button>
      </div>}
      {!current ? (
        !error && <div className="inbox-empty" role="status">
          {!loading && <div className="inbox-illustration" aria-hidden>
            <TrailAnt /><TrailAnt /><Mail size={42} strokeWidth={1.2} />
          </div>}
          {loading ? "Loading messages…" : "No messages yet"}
        </div>
      ) : (
        <div className="inbox-split" data-reading={reading || undefined}>
          <nav className="inbox-list" ref={list} aria-label="Messages" onKeyDown={event => {
            if (!isPlainKey(event)) return;
            const key = event.key.toLowerCase();
            const delta = key === "arrowdown" || key === "j" ? 1 : key === "arrowup" || key === "k" ? -1 : 0;
            if (!delta) return;
            event.preventDefault();
            const rows = Array.from(event.currentTarget.querySelectorAll("button"));
            const next = rows.indexOf(event.target as HTMLButtonElement) + delta;
            rows[next]?.focus();
            if (messages[next]) setSelected(messages[next].id);
          }}>
            {messages.map(message => {
              const name = sender(message.senderWorkerId);
              const [heading, body] = markdownParagraphs(message.markdown);
              const preview = [heading, body].filter(Boolean).join(" · ").slice(0, 240);
              return <button type="button" data-message="" key={message.id} aria-current={message.id === current.id || undefined}
                data-unread={message.readAtMs === null || undefined} onClick={() => select(message.id)}>
                <WorkerMark id={message.senderWorkerId} label={name} />
                <span className="inbox-sender truncate" title={message.senderWorkerId}>{name}</span>
                <time className="tabular" title={formatTimestamp(message.updatedAtMs)}>{formatCompactDateTime(message.updatedAtMs)}</time>
                <span className="inbox-preview">{message.readAtMs === null && <span className="visually-hidden">Unread · </span>}{preview}</span>
              </button>;
            })}
            {error === "more" && <p role="alert" className="text-muted">Could not load older messages.</p>}
            {hasMore && <button type="button" className="inbox-more" aria-disabled={loading || undefined}
              onClick={event => {
                if (loading) return;
                paging.current = { button: event.currentTarget, last: messages.at(-1)!.id };
                void load(true);
              }}>{loading && paging.current ? "Loading…" : error === "more" ? "Retry" : "Load older messages"}</button>}
          </nav>
          <article key={current.id} ref={reader} className="inbox-reader" tabIndex={-1} aria-label="Message">
            <header>
              <WorkerMark id={current.senderWorkerId} label={sender(current.senderWorkerId)} />
              <div className="inbox-identity">
                <h3 title={current.senderWorkerId}>{sender(current.senderWorkerId)}</h3>
                <time className="tabular" title={`Sent ${formatTimestamp(current.createdAtMs)}`}>
                  {current.updatedAtMs !== current.createdAtMs && "Updated "}{formatTimestamp(current.updatedAtMs)}
                </time>
              </div>
              <button type="button" className="bench-copy" aria-disabled={!connected || busy || undefined}
                title="Changes the read status for all operators" onClick={() => {
                  if (connected && !busy) void toggleRead(current);
                }}>
                {unread ? <MailOpen size={15} aria-hidden /> : <Mail size={15} aria-hidden />}
                {unread ? "Mark as read" : "Mark as unread"}
              </button>
            </header>
            {markerError && <p className="alert alert-error" role="alert">{markerError}
              <button type="button" className="bench-copy" disabled={!connected} onClick={() => void toggleRead(current)}>Retry</button>
            </p>}
            {current.taskId && <button type="button" className="task-section-link inbox-task" title={current.taskId}
              onClick={() => current.taskId && onOpenTask(current.taskId)}>Open task #{current.taskId.slice(-6)} <ArrowUpRight size={14} aria-hidden /></button>}
            <MarkdownText markdown={current.markdown} />
          </article>
        </div>
      )}
      {children}
    </WorkbenchShell>
  );
}
