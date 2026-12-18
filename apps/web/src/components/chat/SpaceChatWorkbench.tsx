/**
 * Space Chat workbench (`GET/POST /v1/spaces/{spaceId}/messages`).
 *
 * Renders the Space-scoped chat view of the unified `messages` table with
 * deterministic `@mention` delivery receipts, clickable Task `@handle` links,
 * and an Admin composer with `@handle` autocomplete and `@all` guard.
 */

import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { AlertCircle, ArrowUpRight, AtSign, CheckCircle2, Clock, Inbox, MessageSquare, RefreshCw, Send, ShieldAlert } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { ChatDeliveryOutcome, SnapshotTaskSummary, SpaceMessage, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { isAbortError } from "../../api/http";
import { formatCompactDateTime } from "../../format";
import { isTaskTerminal } from "../../model/taskState";
import { ALL_TASKS, type TaskSpaceSummary } from "../../model/taskSpaces";
import { workerLabel } from "../../model/workerPresence";
import { WorkbenchShell } from "../WorkbenchShell";
import { MarkdownText } from "../taskDetail/MarkdownText";

export interface SpaceChatWorkbenchProps {
  readonly clientRef: RefObject<HubClient | null>;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly currentSpace: string | null;
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly canPost: boolean;
  readonly fallbackRef: RefObject<HTMLButtonElement | null>;
  readonly onOpenTask: (id: string) => void;
  readonly onOpenInbox: () => void;
  readonly onClose: () => void;
  readonly children?: ReactNode;
}

const MENTION_RE = /(?<![A-Za-z0-9_])@(?:task:[A-Za-z0-9_-]+|[a-z0-9][a-z0-9-]{0,31})/gi;
const ALL_MENTION_RE = /(?<![A-Za-z0-9_])@all(?![A-Za-z0-9_-])/i;

function deliveryTone(outcome: ChatDeliveryOutcome): "ok" | "inbox" | "warn" | "error" {
  switch (outcome) {
    case "appended":
      return "ok";
    case "inbox":
      return "inbox";
    case "skipped_finished":
    case "rate_limited":
      return "warn";
    case "rejected":
      return "error";
  }
}

function deliveryLabel(outcome: ChatDeliveryOutcome): string {
  switch (outcome) {
    case "appended":
      return "appended";
    case "skipped_finished":
      return "finished";
    case "inbox":
      return "inbox";
    case "rate_limited":
      return "rate limited";
    case "rejected":
      return "rejected";
  }
}

function newIdempotencyKey(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `web-chat-${crypto.randomUUID()}`;
  }
  return `web-chat-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

export function SpaceChatWorkbench({
  clientRef,
  spaces,
  currentSpace,
  tasks,
  workers,
  canPost,
  fallbackRef,
  onOpenTask,
  onOpenInbox,
  onClose,
  children,
}: SpaceChatWorkbenchProps) {
  const initialSpace = useMemo(() => {
    if (currentSpace && currentSpace !== ALL_TASKS && spaces.some((s) => s.id === currentSpace)) {
      return currentSpace;
    }
    return spaces[0]?.id ?? "general";
  }, [currentSpace, spaces]);

  const [spaceId, setSpaceId] = useState<string>(initialSpace);
  const [messages, setMessages] = useState<SpaceMessage[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);

  const feedRef = useRef<HTMLDivElement | null>(null);
  const composerRef = useRef<HTMLTextAreaElement | null>(null);

  const taskById = useMemo(() => new Map(tasks.map((t) => [t.id, t] as const)), [tasks]);
  const workerById = useMemo(() => new Map(workers.map((w) => [w.workerId, w] as const)), [workers]);

  const activeHandles = useMemo(() => {
    return tasks
      .filter((t) => t.spaceId === spaceId && t.kind === "execution" && !isTaskTerminal(t) && !!t.handle)
      .map((t) => ({ id: t.id, handle: t.handle!, title: t.title, status: t.status }))
      .sort((a, b) => a.handle.localeCompare(b.handle));
  }, [tasks, spaceId]);

  const loadMessages = useCallback(async (targetSpace: string, before: string | null, signal?: AbortSignal) => {
    const client = clientRef.current;
    if (!client) {
      setLoading(false);
      return;
    }
    if (before) setLoadingOlder(true);
    else setLoading(true);
    setError(null);
    try {
      const page = await client.listSpaceMessages(targetSpace, before, signal, 30);
      if (signal?.aborted) return;
      // Hub returns newest-first; display chronologically (oldest top, newest bottom).
      const chronological = [...page.messages].reverse();
      if (before) {
        setMessages((prev) => {
          const seen = new Set(prev.map((m) => m.id));
          return [...chronological.filter((m) => !seen.has(m.id)), ...prev];
        });
      } else {
        setMessages(chronological);
      }
      setNextCursor(page.nextCursor);
    } catch (err: unknown) {
      if (isAbortError(err)) return;
      setError(describeHubError(err, "Failed to load Space Chat."));
    } finally {
      if (!signal?.aborted) {
        setLoading(false);
        setLoadingOlder(false);
      }
    }
  }, [clientRef]);

  useEffect(() => {
    const controller = new AbortController();
    setMessages([]);
    setNextCursor(null);
    setSendError(null);
    void loadMessages(spaceId, null, controller.signal);
    return () => controller.abort();
  }, [spaceId, loadMessages]);

  useEffect(() => {
    if (!loading && !loadingOlder && feedRef.current) {
      feedRef.current.scrollTop = feedRef.current.scrollHeight;
    }
  }, [loading, loadingOlder, messages.length]);

  const insertMention = (handle: string) => {
    setDraft((prev) => {
      const sep = prev.length > 0 && !/\s$/.test(prev) ? " " : "";
      return `${prev}${sep}@${handle} `;
    });
    composerRef.current?.focus();
  };

  const hasAtAll = ALL_MENTION_RE.test(draft);
  const uniqueMentions = useMemo(() => {
    const matches = draft.match(MENTION_RE) ?? [];
    return Array.from(new Set(matches.map((m) => m.toLowerCase())));
  }, [draft]);
  const tooManyMentions = uniqueMentions.length > 5;

  const handleSend = async () => {
    const client = clientRef.current;
    const body = draft.trim();
    if (!client || !body || hasAtAll || tooManyMentions || sending) return;
    setSending(true);
    setSendError(null);
    try {
      const created = await client.postSpaceMessage(spaceId, { markdown: body }, newIdempotencyKey());
      setMessages((prev) => (prev.some((m) => m.id === created.id) ? prev : [...prev, created]));
      setDraft("");
    } catch (err: unknown) {
      setSendError(describeHubError(err, "Failed to post message."));
    } finally {
      setSending(false);
    }
  };

  const renderSender = (msg: SpaceMessage) => {
    if (msg.senderKind === "admin") {
      return <span className="chat-sender-badge" data-kind="admin">Admin</span>;
    }
    if (msg.senderKind === "owner") {
      const worker = msg.senderWorkerId ? workerById.get(msg.senderWorkerId) : undefined;
      return (
        <span className="chat-sender-badge" data-kind="owner">
          Owner · {worker ? workerLabel(worker) : msg.senderWorkerId?.slice(-5) ?? "worker"}
        </span>
      );
    }
    const task = msg.taskId ? taskById.get(msg.taskId) : undefined;
    const worker = msg.senderWorkerId ? workerById.get(msg.senderWorkerId) : undefined;
    const label = task?.handle ? `@${task.handle}` : msg.taskId ? `#${msg.taskId.slice(-6)}` : "Task";
    return (
      <span className="chat-sender-task">
        {msg.taskId ? (
          <button
            type="button"
            className="chat-task-link mono"
            onClick={() => onOpenTask(msg.taskId!)}
            title={task?.title ?? msg.taskId}
          >
            {label}
            <ArrowUpRight size={12} aria-hidden="true" />
          </button>
        ) : (
          <span className="chat-sender-badge" data-kind="task">{label}</span>
        )}
        {task?.title && <span className="chat-task-title truncate">{task.title}</span>}
        {worker && <span className="chat-worker-attr">via {workerLabel(worker)}</span>}
      </span>
    );
  };

  return (
    <WorkbenchShell
      label="Space Chat"
      fallbackRef={fallbackRef}
      onClose={onClose}
      className="chat-workbench"
      header={
        <div className="chat-header">
          <div className="chat-header-left">
            <MessageSquare size={16} strokeWidth={1.8} aria-hidden="true" />
            <h2 className="chat-header-title">Space Chat</h2>
            <select
              className="input chat-space-select"
              aria-label="Chat Space"
              value={spaceId}
              onChange={(e) => setSpaceId(e.target.value)}
            >
              {spaces.map((s) => (
                <option key={s.id} value={s.id}>{s.name} ({s.id})</option>
              ))}
            </select>
          </div>
          <div className="chat-header-actions">
            <button
              type="button"
              className="icon-button"
              aria-label="Refresh Space Chat"
              title="Refresh"
              onClick={() => void loadMessages(spaceId, null)}
              disabled={loading}
            >
              <RefreshCw size={15} className={loading ? "spin" : undefined} aria-hidden="true" />
            </button>
          </div>
        </div>
      }
    >
      <div className="chat-body" inert={!!children || undefined}>
        {activeHandles.length > 0 && (
          <div className="chat-handles-bar" aria-label="Active Task handles in this Space">
            <span className="chat-handles-label">
              <AtSign size={12} aria-hidden="true" />
              Active handles
            </span>
            <div className="chat-handles-list">
              {activeHandles.map((t) => (
                <button
                  key={t.id}
                  type="button"
                  className="chat-handle-chip mono"
                  title={`Insert @${t.handle} (${t.title} · ${t.status})`}
                  onClick={() => insertMention(t.handle)}
                >
                  @{t.handle}
                </button>
              ))}
            </div>
          </div>
        )}

        {error && (
          <div className="alert alert-error hub-surface-alert" role="alert">
            <span>{error}</span>
            <button type="button" className="button button-sm" onClick={() => void loadMessages(spaceId, null)}>
              Retry
            </button>
          </div>
        )}

        <div ref={feedRef} className="chat-feed" role="log" aria-label={`Messages in ${spaceId}`}>
          {nextCursor && (
            <div className="chat-load-older">
              <button
                type="button"
                className="button button-sm"
                disabled={loadingOlder}
                onClick={() => void loadMessages(spaceId, nextCursor)}
              >
                {loadingOlder ? "Loading older…" : "Load older messages"}
              </button>
            </div>
          )}

          {loading ? (
            <p className="hub-empty-hint">Loading Space Chat…</p>
          ) : messages.length === 0 ? (
            <div className="chat-empty">
              <p>No Space Chat messages in <code>{spaceId}</code> yet.</p>
              <p className="text-muted">
                Mention active Tasks with <code>@handle</code> or <code>@task:&lt;id&gt;</code> to forward messages through live Append control.
              </p>
            </div>
          ) : (
            messages.map((msg) => (
              <article key={msg.id} className="chat-message" data-sender={msg.senderKind}>
                <header className="chat-message-head">
                  {renderSender(msg)}
                  <div className="chat-message-meta">
                    {msg.inInbox && (
                      <button
                        type="button"
                        className="chat-inbox-pill"
                        onClick={onOpenInbox}
                        title="Also surfaced in Operator Inbox"
                      >
                        <Inbox size={11} aria-hidden="true" />
                        <span>In Inbox</span>
                      </button>
                    )}
                    <time className="tabular text-muted">{formatCompactDateTime(msg.createdAtMs)}</time>
                  </div>
                </header>

                <div className="chat-message-body">
                  <MarkdownText markdown={msg.markdown} />
                </div>

                {msg.decision && (
                  <div className="chat-decision-box" data-state={msg.answer ? "answered" : msg.withdrawnAtMs ? "withdrawn" : "pending"}>
                    <div className="chat-decision-head">
                      <span>
                        {msg.answer
                          ? "Decision answered"
                          : msg.withdrawnAtMs
                            ? "Decision withdrawn"
                            : "Decision requested"}
                      </span>
                      <button type="button" className="button button-sm button-ghost" onClick={onOpenInbox}>
                        {msg.answer ? "View in Inbox" : "Answer in Inbox"}
                      </button>
                    </div>
                    {msg.decision.choices.length > 0 && (
                      <div className="chat-decision-choices">
                        {msg.decision.choices.map((choice) => (
                          <span
                            key={choice.id}
                            className="hub-pill"
                            data-chosen={msg.answer?.choiceId === choice.id || undefined}
                          >
                            {choice.label}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                )}

                {msg.deliveries.length > 0 && (
                  <footer className="chat-deliveries" aria-label="Mention delivery receipts">
                    {msg.deliveries.map((d, idx) => {
                      const tone = deliveryTone(d.outcome);
                      return (
                        <span
                          key={`${d.target}-${idx}`}
                          className="chat-delivery-pill mono"
                          data-tone={tone}
                          title={d.requestId ? `${d.target} · ${d.outcome} (${d.requestId})` : `${d.target} · ${d.outcome}`}
                        >
                          {tone === "ok" ? <CheckCircle2 size={11} aria-hidden="true" /> :
                            tone === "inbox" ? <Inbox size={11} aria-hidden="true" /> :
                              tone === "warn" ? <Clock size={11} aria-hidden="true" /> :
                                <AlertCircle size={11} aria-hidden="true" />}
                          <span>{d.target}</span>
                          <span className="chat-delivery-outcome">{deliveryLabel(d.outcome)}</span>
                        </span>
                      );
                    })}
                  </footer>
                )}
              </article>
            ))
          )}
        </div>

        {canPost && (
          <form
            className="chat-composer"
            onSubmit={(e) => {
              e.preventDefault();
              void handleSend();
            }}
          >
            {sendError && (
              <div className="alert alert-error hub-surface-alert" role="alert">
                <span>{sendError}</span>
              </div>
            )}
            {(hasAtAll || tooManyMentions) && (
              <div className="chat-composer-guard" role="alert">
                <ShieldAlert size={13} aria-hidden="true" />
                <span>
                  {hasAtAll
                    ? "@all is disabled by Hub policy. Mention specific @handles instead."
                    : `Too many unique mentions (${uniqueMentions.length}/5 max per message).`}
                </span>
              </div>
            )}
            <textarea
              ref={composerRef}
              className="chat-textarea"
              rows={2}
              value={draft}
              placeholder={`Message #${spaceId}… use @handle to route to a live Task (⌘Enter to send)`}
              aria-label={`Message ${spaceId}`}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                  e.preventDefault();
                  void handleSend();
                }
              }}
            />
            <div className="chat-composer-bar">
              <span className="text-muted tabular">
                {uniqueMentions.length > 0 ? `${uniqueMentions.length}/5 mentions` : "No mentions · persisted only"}
              </span>
              <button
                type="submit"
                className="button button-sm button-primary"
                disabled={sending || !draft.trim() || hasAtAll || tooManyMentions}
              >
                <Send size={13} aria-hidden="true" />
                <span>{sending ? "Sending…" : "Send"}</span>
              </button>
            </div>
          </form>
        )}
      </div>
      {children}
    </WorkbenchShell>
  );
}
