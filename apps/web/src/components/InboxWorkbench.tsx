import "./inbox.css";
import { Button } from "../shared/ui/Button";
import { MasterDetail } from "../shared/ui/PanelLayout";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { ArrowLeft, ArrowUpRight, ChevronDown, Mail, MailOpen } from "lucide-react";
import type { AnswerInboxRequest, InboxMessage, SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { formatCompactDateTime, formatTimestamp } from "../format";
import { compactInboxPreview, inboxSemantic, type InboxSemantic } from "../model/triage";
import { workerOsFamily } from "../model/workerInventory";
import { workerLabel } from "../model/workerPresence";
import type { useInbox } from "../state/useInbox";
import { Popover } from "../shared/ui/Popover";
import { isPlainKey } from "../shared/ui/isPlainKey";
import { WorkspaceDrawer } from "./workspace/WorkspaceDrawer";
import { TrailAnt } from "./TrailAnt";
import { WorkerMark } from "./workers/WorkerMark";
import { useReportPosition } from "./taskDetail/useReportPosition";
import { MarkdownText } from "./taskDetail/MarkdownText";

type InboxState = ReturnType<typeof useInbox>;
type InboxProp = Omit<
  InboxState,
  "hasPendingDecisions" | "summaryByTask" | "decisionAction" | "answerMessage" | "withdrawMessage"
> &
  Partial<
    Pick<
      InboxState,
      "hasPendingDecisions" | "summaryByTask" | "decisionAction" | "answerMessage" | "withdrawMessage"
    >
  >;

interface Props {
  inbox: InboxProp;
  workers: readonly WorkerRecord[];
  tasks: readonly SnapshotTaskSummary[];
  connected: boolean;
  readOnly?: boolean;
  focusMessageId?: string;
  focusTaskId?: string | null;
  fallbackRef: RefObject<HTMLButtonElement | null>;
  onOpenTask: (id: string) => void;
  onClose: () => void;
  children?: ReactNode;
}

function decisionStateOf(message: InboxMessage): "pending" | "answered" | "withdrawn" | null {
  if (!message.decision) return null;
  if (message.answer) return "answered";
  if (message.withdrawnAtMs != null) return "withdrawn";
  return "pending";
}

function appendOutcomeLabel(outcome: string): string {
  switch (outcome) {
    case "accepted": return "Append accepted";
    case "rejected": return "Append rejected";
    case "unsupported": return "Append unsupported";
    case "unavailable": return "Append unavailable";
    case "uncertain": return "Append uncertain";
    default: return outcome;
  }
}

export function InboxWorkbench({ inbox, workers, tasks, connected, readOnly, focusMessageId, focusTaskId, fallbackRef, onOpenTask, onClose, children }: Props) {
  const {
    messages: loaded,
    marker,
    loading,
    error,
    hasMore,
    load,
    toggleRead,
    decisionAction,
    answerMessage,
    withdrawMessage,
  } = inbox;
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [semanticFilter, setSemanticFilter] = useState<Exclude<InboxSemantic, null> | null>(null);
  const [taskFilter, setTaskFilter] = useState<string | null>(focusTaskId ?? null);
  const [selected, setSelected] = useState<string | null>(focusMessageId ?? null);
  useEffect(() => {
    setTaskFilter(focusTaskId ?? null);
    setSelected(focusMessageId ?? null);
    setReading(!!focusMessageId);
  }, [focusTaskId, focusMessageId]);
  const [reading, setReading] = useState(!!focusMessageId);
  const [selectedChoiceId, setSelectedChoiceId] = useState<string | null>(null);
  const [freeTextAnswer, setFreeTextAnswer] = useState("");
  const split = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLElement>(null);
  const reader = useRef<HTMLDivElement>(null);
  const returning = useRef(false);
  const filter = useRef<HTMLButtonElement>(null);
  const paging = useRef<{ button: HTMLButtonElement; last: string } | null>(null);
  // Never replace a message under the reader when its shared marker changes.
  const messages = useMemo(() => {
    let list = loaded;
    if (taskFilter) list = list.filter((message) => message.taskId === taskFilter);
    if (unreadOnly) list = list.filter((message) => message.readAtMs === null || message.id === selected);
    if (semanticFilter) {
      list = list.filter((message) => {
        const semantic = inboxSemantic(message.markdown).semantic;
        return semanticFilter === "decision"
          ? decisionStateOf(message) === "pending" || semantic === "decision"
          : semantic === semanticFilter;
      });
    }
    return [...list].sort((a, b) => Number(decisionStateOf(b) === "pending") - Number(decisionStateOf(a) === "pending"));
  }, [loaded, taskFilter, unreadOnly, semanticFilter, selected]);
  const current = messages.find(message => message.id === selected) ?? (selected && selected === focusMessageId ? undefined : messages[0]);
  const index = current ? messages.indexOf(current) : -1;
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
  const previews = useMemo(() => messages.map(message => compactInboxPreview(message.markdown)), [messages]);
  const triageSource = useMemo(
    () => taskFilter ? loaded.filter(message => message.taskId === taskFilter) : loaded,
    [loaded, taskFilter],
  );
  const triageCounts = useMemo(() => triageSource.reduce((counts, message) => {
    if (message.readAtMs === null) counts.unread += 1;
    if (decisionStateOf(message) === "pending" || inboxSemantic(message.markdown).semantic === "decision") counts.decision += 1;
    const semantic = inboxSemantic(message.markdown).semantic;
    if (semantic === "merged") counts.merged += 1;
    if (semantic === "failed") counts.failed += 1;
    return counts;
  }, { unread: 0, decision: 0, merged: 0, failed: 0 }), [triageSource]);
  const semantic = current ? inboxSemantic(current.markdown) : { semantic: null, markdown: "" };
  const busy = marker !== null && !marker.error;
  const decisionBusy = decisionAction != null && !decisionAction.error;
  const unread = current?.readAtMs === null;
  const markerError = current && marker?.id === current.id && marker.read === unread ? marker.error : null;
  const decisionError = current && decisionAction?.id === current.id ? decisionAction.error ?? null : null;

  useEffect(() => {
    setSelectedChoiceId(null);
    setFreeTextAnswer("");
  }, [current?.id]);

  async function submitDecision(message: InboxMessage) {
    if (readOnly || !connected || decisionBusy || !answerMessage) return;
    const trimmed = freeTextAnswer.trim();
    const payload: AnswerInboxRequest | null = selectedChoiceId
      ? { choiceId: selectedChoiceId }
      : trimmed
        ? { text: trimmed }
        : null;
    if (!payload) return;
    const ok = await answerMessage(message, payload);
    if (ok) {
      setSelectedChoiceId(null);
      setFreeTextAnswer("");
    }
  }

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
  function changeTriage(next: "all" | "unread" | "decision" | "merged" | "failed") {
    paging.current = null;
    const keep = next === "all"
      ? true
      : current && (next === "unread"
        ? current.readAtMs === null
        : next === "decision"
          ? decisionStateOf(current) === "pending" || inboxSemantic(current.markdown).semantic === "decision"
          : inboxSemantic(current.markdown).semantic === next);
    if (!keep) {
      setSelected(null);
      setReading(false);
      if (list.current) list.current.scrollTop = 0;
    }
    setUnreadOnly(next === "unread");
    setSemanticFilter(next === "all" || next === "unread" ? null : next);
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
    <WorkspaceDrawer label="Inbox" className="inbox-bench" fallbackRef={fallbackRef} onClose={onClose}
      onStep={children ? undefined : delta => {
        const next = messages[index + delta];
        if (next) select(next.id);
      }}
      header={<div className="bench-nav">
        <button type="button" className="inbox-back" hidden={!reading} aria-label="Back to messages" onClick={event => {
          // Move focus inside the modal before hiding the compact back button.
          event.currentTarget.closest<HTMLElement>(".bench")?.focus({ preventScroll: true });
          if (unreadOnly && !unread) setSelected(nextUnread());
          returning.current = true;
          setReading(false);
        }}><ArrowLeft size={16} aria-hidden /></button>
        <h2>Inbox</h2>
        <span className="text-muted inbox-shared">{readOnly ? "Read only" : connected ? "Shared" : "Reconnecting…"}</span>
        {taskFilter && (
          <button
            type="button"
            className="hub-pill hub-pill-accent inbox-task-filter-chip"
            title={`Filtered to ${taskTitle(taskFilter)} · Click to show all Inbox messages`}
            onClick={() => setTaskFilter(null)}
          >
            <span className="truncate">{taskTitle(taskFilter)}</span>
            <span aria-hidden="true">×</span>
          </button>
        )}
      </div>}
    >
      {error === "refresh" && <div className="alert alert-error" role="alert">Could not refresh Inbox.
        <button type="button" className="bench-copy" disabled={loading} onClick={() => void load()}>Retry</button>
      </div>}
      {loaded.length > 0 && <div className="inbox-triage" role="group" aria-label="Inbox triage filters" title="Counts reflect loaded messages">
        <button type="button" aria-label="All" aria-pressed={!unreadOnly && !semanticFilter} onClick={() => changeTriage("all")}>All <span aria-hidden>{triageSource.length}</span></button>
        <button type="button" ref={filter} aria-label="Unread" aria-pressed={unreadOnly} onClick={() => changeTriage(unreadOnly ? "all" : "unread")}>Unread <span aria-hidden>{triageCounts.unread}</span></button>
        {triageCounts.decision > 0 && <button type="button" aria-label="Decision" aria-pressed={semanticFilter === "decision"} onClick={() => changeTriage("decision")}>Decision <span aria-hidden>{triageCounts.decision}</span></button>}
        {triageCounts.failed > 0 && <button type="button" aria-label="Failed" aria-pressed={semanticFilter === "failed"} onClick={() => changeTriage("failed")}>Failed <span aria-hidden>{triageCounts.failed}</span></button>}
        {triageCounts.merged > 0 && <button type="button" aria-label="Merged" aria-pressed={semanticFilter === "merged"} onClick={() => changeTriage("merged")}>Merged <span aria-hidden>{triageCounts.merged}</span></button>}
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
        <MasterDetail ref={split} layout="stack" reading={reading} inert={children ? true : undefined}>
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
              const dState = decisionStateOf(message);
              const state = inboxSemantic(message.markdown).semantic;
              return <button type="button" data-message="" key={message.id} aria-current={message.id === current.id || undefined}
                tabIndex={message.id === current.id ? 0 : -1}
                data-unread={message.readAtMs === null || undefined}
                data-decision={dState ?? undefined}
                data-semantic={state ?? undefined}
                onClick={() => select(message.id)}>
                <span className="inbox-sender truncate" title={title}>{title}</span>
                <time className="tabular" title={formatTimestamp(message.createdAtMs)}>{formatCompactDateTime(message.createdAtMs)}</time>
                <span className="inbox-byline">
                  {attribution(message.senderWorkerId)}
                  {!dState && state && <span className="inbox-state">{state[0].toUpperCase() + state.slice(1)}</span>}
                  {dState === "pending" && <span className="inbox-decision-pill" data-state="pending">Decision</span>}
                  {dState === "answered" && <span className="inbox-decision-pill" data-state="answered">Answered</span>}
                  {dState === "withdrawn" && <span className="inbox-decision-pill" data-state="withdrawn">Withdrawn</span>}
                  {unreadOnly && message.readAtMs !== null && <span>Read</span>}
                </span>
                <span className="inbox-preview">{message.readAtMs === null && <span className="visually-hidden">Unread · </span>}{previews[i]}</span>
              </button>;
            })}
            {error === "more" && <p role="alert" className="text-muted">Could not load older messages.</p>}
            {more}
          </nav>
          <article key={current.id} className="inbox-reader" data-semantic={semantic.semantic ?? undefined} aria-label="Message">
            <header>
              <button type="button" className="inbox-task" title={current.taskId}
                aria-label={`Open task ${taskTitle(current.taskId)}`} onClick={() => onOpenTask(current.taskId)}>
                <span className="truncate">{taskTitle(current.taskId)}</span>
                <ArrowUpRight size={15} aria-hidden />
              </button>
              <Popover align="start" className="inbox-details" label="Message details" trigger={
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
              <button type="button" className="bench-copy" disabled={readOnly || !connected || busy}
                aria-busy={busy && marker.id === current.id || undefined}
                title="Changes the read status for all operators" onClick={() => {
                  if (!readOnly && connected && !busy) void toggleRead(current);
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
              <div className="inbox-semantic-label" data-semantic={semantic.semantic ?? undefined}>{semantic.semantic && semantic.semantic.replace(/^./, c => c.toUpperCase())}</div>
              <MarkdownText compactGitHubLinks markdown={semantic.markdown} />
              {current.decision && (
                <section className="inbox-decision-panel" aria-label="Decision request">
                  {current.answer ? (
                    <div className="inbox-decision-receipt">
                      <div className="inbox-decision-head">
                        <strong>Answered</strong>
                        <span
                          className="inbox-append-outcome"
                          data-outcome={current.answer.appendResult.outcome}
                        >
                          {appendOutcomeLabel(current.answer.appendResult.outcome)}
                          {current.answer.appendResult.reason ? ` · ${current.answer.appendResult.reason}` : ""}
                        </span>
                      </div>
                      <p className="inbox-decision-answer">
                        {current.answer.choiceId
                          ? current.decision.choices.find((c) => c.id === current.answer?.choiceId)?.label ?? current.answer.choiceId
                          : current.answer.text}
                      </p>
                      <p className="inbox-decision-meta">
                        {current.answer.answeredBy.kind === "admin"
                          ? "Admin"
                          : `Worker ${current.answer.answeredBy.workerId}`}
                        {" · "}
                        {formatTimestamp(current.answer.answeredAtMs)}
                      </p>
                    </div>
                  ) : current.withdrawnAtMs != null ? (
                    <div className="inbox-decision-receipt">
                      <div className="inbox-decision-head">
                        <strong>Decision withdrawn</strong>
                      </div>
                      <p className="inbox-decision-meta">{formatTimestamp(current.withdrawnAtMs)}</p>
                    </div>
                  ) : (
                    <form
                      className="inbox-decision-form"
                      onSubmit={(event) => {
                        event.preventDefault();
                        void submitDecision(current);
                      }}
                    >
                      <div className="inbox-decision-head">
                        <strong>Decision required</strong>
                        <span className="text-muted">One-shot response forwarded to originating Task</span>
                      </div>
                      {current.decision.choices.length > 0 && (
                        <div className="inbox-choice-list" role="radiogroup" aria-label="Decision choices">
                          {current.decision.choices.map((choice) => {
                            const active = selectedChoiceId === choice.id;
                            return (
                              <button
                                key={choice.id}
                                type="button"
                                role="radio"
                                aria-checked={active}
                                className="inbox-choice-btn"
                                data-selected={active || undefined}
                                disabled={readOnly || !connected || decisionBusy}
                                onClick={() => {
                                  setSelectedChoiceId(active ? null : choice.id);
                                  if (!active) setFreeTextAnswer("");
                                }}
                              >
                                <span>{choice.label}</span>
                                <span className="mono text-muted">{choice.id}</span>
                              </button>
                            );
                          })}
                        </div>
                      )}
                      <label className="visually-hidden" htmlFor="inbox-decision-text">
                        Free-text response
                      </label>
                      <textarea
                        id="inbox-decision-text"
                        className="input inbox-decision-textarea"
                        rows={2}
                        placeholder={
                          current.decision.choices.length > 0
                            ? "Or write a custom response instead of picking a choice…"
                            : "Write a response to forward to the originating Task…"
                        }
                        value={freeTextAnswer}
                        disabled={readOnly || !connected || decisionBusy}
                        onChange={(event) => {
                          setFreeTextAnswer(event.target.value);
                          if (event.target.value.trim()) setSelectedChoiceId(null);
                        }}
                      />
                      {decisionError && (
                        <p className="alert alert-error" role="alert">
                          {decisionError}
                        </p>
                      )}
                      <div className="inbox-decision-actions">
                        <Button
                          type="submit"
                          variant="primary" size="sm"
                          disabled={readOnly || !connected || decisionBusy || (!selectedChoiceId && !freeTextAnswer.trim())}
                        >
                          {decisionBusy && decisionAction?.kind === "answer" ? "Submitting…" : "Submit answer"}
                        </Button>
                        {withdrawMessage && (
                          <Button
                            variant="ghost" size="sm"
                            disabled={readOnly || !connected || decisionBusy}
                            onClick={() => void withdrawMessage(current)}
                          >
                            {decisionBusy && decisionAction?.kind === "withdraw" ? "Withdrawing…" : "Withdraw"}
                          </Button>
                        )}
                      </div>
                    </form>
                  )}
                </section>
              )}
            </div>
          </article>
        </MasterDetail>
      )}
      {children}
    </WorkspaceDrawer>
  );
}
