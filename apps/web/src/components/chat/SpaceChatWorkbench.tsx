import { Button, IconButton } from "../../shared/ui/Button";
import "./chat.css";
import { FilterResults, type FilterSwitch } from "../../shared/ui/FilterResults";
import { SelectionLine } from "../../shared/ui/SelectionLine";
import { EmptyState } from "../../shared/ui/EmptyState";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { ChevronDown, ChevronUp, MessageSquare, RefreshCw, Search, Send, X } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { SpaceMessage, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { chatTarget, indexChatTasks, mentions } from "../../model/chatTargets";

const MENTIONS_SPLIT_RE = new RegExp(`(${mentions.source})`, "g");
const COMMIT_SHA_SPLIT_RE = /(?<=\b(?:head|merge|commit) )([a-f0-9]{40})\b/i;
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { useDispatchSelector, type DispatchState } from "../../state/DispatchContext";
import type { useSpaceFeed } from "../../state/useSpaceFeed";
import { WorkspaceDrawer } from "../workspace/WorkspaceDrawer";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { Kbd } from "../Kbd";
import { ChatRouting } from "./ChatRouting";
import { ChatBody } from "./ChatBody";
import {
  applyMentionToDraft,
  buildChatRows,
  chatParticipants,
  decisionLabel,
  dayDividerLabel,
  filterChatRows,
  mentionCandidatesOf,
  mentionPreview,
  mentionableTargets,
  messageDayKey,
  messageProse,
  recentChatRoutes,
  soleRecipient,
  type ChatFilter,
} from "./chatModel";
import { useChatAutoScroll, useChatSearch } from "./useChatSearch";

interface Props {
  clientRef: RefObject<HubClient | null>;
  spaceId?: string;
  focusMessageId?: string;
  workers: readonly WorkerRecord[];
  canPost: boolean;
  feed: ReturnType<typeof useSpaceFeed>;
  fallbackRef: RefObject<HTMLButtonElement | null>;
  onCopyText: (label: string, text: string) => void;
  onOpenTask: (id: string) => void;
  onOpenInbox?: (id: string) => void;
  onClose: () => void;
}

const draftBySpace = new Map<string, { text: string; key?: string }>();
interface LogPosition {
  top: number;
  anchor?: string;
  offset: number;
}
interface ReadingPosition extends LogPosition {
  spaceId?: string;
  query: string | null;
  activeHit?: string;
  filter: ChatFilter;
  participant: string | null;
  beforeSearch?: LogPosition;
}
const positions = new WeakMap<Props["clientRef"], ReadingPosition>();
const FILTERS: readonly ChatFilter[] = ["All", "Handoffs", "Selected task"];

export function SpaceChatWorkbench({ clientRef, spaceId, focusMessageId, workers, canPost, feed, fallbackRef, onCopyText, onOpenTask: locate, onOpenInbox, onClose }: Props) {
  const tasks = useDispatchSelector((s) => s.tasks);
  const taskById = useMemo(() => new Map(tasks.map(task => [task.id, task])), [tasks]);
  const chatTaskIndex = useMemo(() => indexChatTasks(tasks, taskById), [tasks, taskById]);
  const workerById = useMemo(() => new Map(workers.map(worker => [worker.workerId, worker])), [workers]);
  const selected = useWorkspaceStore(state => state.locatedTaskId);
  const [initial] = useState(() => {
    const saved = positions.get(clientRef);
    return saved && saved.spaceId === spaceId && !focusMessageId ? saved : undefined;
  });
  const [aside, setAside] = useState(false);
  const [filter, setFilter] = useState<ChatFilter>(initial?.filter ?? "All");
  const [participant, setParticipant] = useState<string | null>(initial?.participant ?? null);
  const messages = useMemo(
    () => buildChatRows(feed.messages, taskById, tasks, workerById),
    [feed.messages, taskById, tasks, workerById],
  );
  const participants = useMemo(() => chatParticipants(messages), [messages]);
  const routes = useMemo(() => recentChatRoutes(messages), [messages]);
  const visible = useMemo(
    () => filterChatRows(messages, filter, selected, participant),
    [messages, filter, selected, participant],
  );
  const {
    query, searching, term, hits, hitIndex, activeHit, hit,
    searchButton, searchInput, openSearch, closeSearch, moveHit, changeQuery,
  } = useChatSearch(visible, initial);
  const hitIds = useMemo(() => new Set(hits.map(row => row.msg.id)), [hits]);
  const [routesExpanded, setRoutesExpanded] = useState(false);
  const switchMotion = useRef<FilterSwitch>(null);
  const log = useRef<HTMLDivElement>(null);
  const follow = useRef(!focusMessageId && !initial);
  const match = useRef<HTMLElement>(null);
  const [located, setLocated] = useState(!focusMessageId);
  const pages = useRef(new Set<string>());
  const { pending, resetPending } = useChatAutoScroll(log, searching, visible, filter, participant ?? "", follow);
  useEffect(() => {
    pages.current.clear();
    follow.current = !focusMessageId && !initial;
    setLocated(!focusMessageId);
  }, [focusMessageId]);
  const restore = useRef<LogPosition | undefined>(initial);
  const beforeSearch = useRef(initial?.beforeSearch);
  useLayoutEffect(() => {
    const node = log.current;
    if (!node || !feed.ready || feed.busy) return;
    // Paging can prepend history while search is open. Restore by message, not absolute pixels.
    const saved = (!searching && !follow.current && beforeSearch.current) || restore.current;
    if (!searching) beforeSearch.current = undefined;
    if (!saved) return;
    const row = Array.from(node.querySelectorAll<HTMLElement>("[data-message]")).find(item => item.dataset.message === saved.anchor);
    node.scrollTop = row ? node.scrollTop + row.getBoundingClientRect().top - node.getBoundingClientRect().top - saved.offset : saved.top;
    restore.current = undefined;
    positions.delete(clientRef);
  }, [feed.ready, feed.busy, aside, visible, searching]);
  function remember() {
    const node = log.current!;
    const top = node.getBoundingClientRect().top;
    const row = Array.from(node.querySelectorAll<HTMLElement>("[data-message]")).find(item => item.getBoundingClientRect().bottom > top);
    return { top: node.scrollTop, anchor: row?.dataset.message, offset: row ? row.getBoundingClientRect().top - top : 0 };
  }
  function holdPosition() {
    follow.current = false;
    restore.current = remember();
  }
  function onOpenTask(id: string) {
    follow.current = false;
    if (window.matchMedia?.("(max-width: 768px)").matches) {
      positions.set(clientRef, { ...remember(), spaceId, filter, participant, query, activeHit, beforeSearch: beforeSearch.current });
      onClose();
    } else if (!aside) {
      restore.current = remember();
      setAside(true);
    }
    locate(id);
  }
  useLayoutEffect(() => {
    if (searching || located || !feed.ready || feed.error || !feed.connected) return;
    if (match.current) {
      follow.current = false;
      // The finder releases its modal focus scope after the drawer mounts.
      const frame = requestAnimationFrame(() => {
        match.current?.focus({ preventScroll: true });
        match.current?.scrollIntoView?.({ block: "center" });
        setLocated(true);
      });
      return () => cancelAnimationFrame(frame);
    } else if (!feed.busy && feed.cursor && pages.current.size < 3 && !pages.current.has(feed.cursor)) {
      // Use only Hub continuations. Leave deeper history to explicit paging.
      pages.current.add(feed.cursor);
      void feed.load(feed.cursor);
    }
  }, [searching, located, feed.ready, feed.connected, feed.busy, feed.messages, feed.cursor, feed.error, feed.load]);
  function commitChip(sha: string) {
    return <button className="chat-sha" title={`Copy ${sha}`} aria-label={`Copy commit ${sha}`}
      onClick={() => onCopyText("commit SHA", sha)}>{term && sha.includes(term) ? sha : sha.slice(0, 7)}</button>;
  }
  function renderText(text: string, message: SpaceMessage) {
    return text.split(MENTIONS_SPLIT_RE).map((part, i) => {
      if (i % 2 === 0) return part.split(COMMIT_SHA_SPLIT_RE).map((token, j) =>
        j % 2 ? <span key={j}>{commitChip(token)}</span> : token);
      const target = part.slice(1);
      if (!message.mentions.includes(target) && !target.startsWith("task:")) return part;
      const { task, label } = chatTarget(message, target, tasks, chatTaskIndex);
      return task ? <button key={i} className="chat-link" title={task.title} onClick={() => onOpenTask(task.id)}>{label}</button>
        : <span key={i} className="chat-mention">{label}</span>;
    });
  }
  return <WorkspaceDrawer className={aside ? "chat-aside" : "chat-ledger"} label="Space Chat" fallbackRef={fallbackRef} onClose={onClose}
    header={<h2><MessageSquare size={16} />Space Chat <small className="truncate">{spaceId}</small></h2>}
    actions={<>
      {aside && <Button size="sm" onClick={() => { holdPosition(); setAside(false); requestAnimationFrame(() => searchButton.current?.focus({ preventScroll: true })); }}>Full ledger</Button>}
      <IconButton ref={searchButton} label="Search loaded messages" aria-expanded={searching}
        onClick={() => {
          if (searching) closeSearch();
          else {
            beforeSearch.current = remember();
            openSearch();
          }
        }}><Search size={14} /></IconButton>
      <IconButton label="Refresh Space Chat" disabled={!feed.connected || feed.busy || !spaceId} onClick={() => void feed.load()}><RefreshCw size={14} /></IconButton>
    </>}>
    {feed.error && <EmptyState>{feed.error}</EmptyState>}
    {!located && feed.ready && !feed.error && <EmptyState>
      {feed.busy ? "Finding message…" : feed.cursor ? "Message outside loaded history. Load older messages to continue." : "Message no longer available."}
    </EmptyState>}
    {!!routes.size && <>
      <div className="chat-routes-summary">
        <button type="button" aria-expanded={routesExpanded} onClick={() => setRoutesExpanded(open => !open)}>
          <span>Recent handoffs</span>
          <span className="chat-route-count">{routes.size}</span>
          <ChevronDown size={13} aria-hidden />
        </button>
      </div>
      {routesExpanded && <nav className="chat-routes" aria-label="Recent handoffs">
        {[...routes].map(([key, route]) => <button key={key} data-status={route.status} onClick={() => onOpenTask(route.id)} aria-pressed={route.id === selected}>
          <span>{route.from}</span> → <strong>{route.to}</strong>{route.pr && <small>PR #{route.pr}</small>}
        </button>)}
      </nav>}
    </>}
    {!!messages.length && <div className="chat-filters" role="group" aria-label="Filter messages">
      <SelectionLine value={filter} />
      {FILTERS.map(name => <button key={name} aria-pressed={filter === name}
        disabled={name === "Selected task" && !selected} onClick={event => {
          if (name === filter) return;
          switchMotion.current?.(event.detail);
          setLocated(true);
          if (!searching) follow.current = true;
          setFilter(name);
        }}><span className="control-content">{name}</span></button>)}
      {participants.length >= 2 && (
        <select
          className="chat-participant-select"
          aria-label="Filter by participant"
          value={participant ?? ""}
          onChange={(e) => setParticipant(e.target.value || null)}
        >
          <option value="">Everyone</option>
          {participants.map(name => (
            <option key={name} value={name}>{name}</option>
          ))}
        </select>
      )}
    </div>}
    {searching && <div className="chat-search drawer-tools" role="search" aria-label="Loaded messages"
      onKeyDown={event => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === "Escape") { event.preventDefault(); closeSearch(); }
        if (event.key === "Enter" && event.target === searchInput.current) {
          event.preventDefault();
          moveHit(event.shiftKey ? -1 : 1);
        }
      }}>
      <input ref={searchInput} className="input" type="search" aria-label="Find in loaded messages"
        placeholder="Search loaded messages" value={query ?? ""}
        onChange={event => changeQuery(event.target.value)} />
      <span className="tabular" role="status">{!term ? "Loaded only" : hits.length
        ? `${hitIndex + 1} / ${hits.length}` : "No matches in loaded messages"}</span>
      <IconButton label="Previous match" disabled={hits.length < 2} onClick={() => moveHit(-1)}><ChevronUp size={14} /></IconButton>
      <IconButton label="Next match" disabled={hits.length < 2} onClick={() => moveHit(1)}><ChevronDown size={14} /></IconButton>
      <IconButton label="Close search" onClick={closeSearch}><X size={14} /></IconButton>
    </div>}
    <div className="chat-columns" aria-hidden="true">
      <span>Time</span><span>From<span className="chat-short-scope"> / Tag</span></span>
      <span>To</span><span>Hub<span className="chat-long-scope"> receipt</span></span><span>Author tag</span><span>Message summary</span>
    </div>
    <div className="chat-feed" role="log" aria-label={`Messages in ${spaceId ?? "Space"}`} ref={log}
      onScroll={e => {
        if (feed.busy && restore.current) restore.current = remember();
        if (searching) return;
        const n = e.currentTarget;
        const atEnd = n.scrollHeight - n.scrollTop - n.clientHeight < 48;
        follow.current = atEnd;
        if (atEnd) resetPending();
      }}>
      <div>
        {feed.cursor && <Button size="sm" disabled={!feed.connected || feed.busy} onClick={() => {
          holdPosition();
          void feed.load(feed.cursor);
        }}>Load older messages</Button>}
        {!feed.error && !feed.messages.length && feed.connected && <EmptyState>{!spaceId ? "Choose a Space." : !feed.ready || feed.busy ? "Loading Space Chat…" : "No messages in this Space yet."}</EmptyState>}
        <FilterResults ref={switchMotion} scroll={log} empty={!visible.length}
          ready={feed.ready && feed.connected && !feed.busy && !feed.error && !searching}>
          {!!messages.length && !visible.length && !feed.error && <EmptyState>
            {!feed.connected ? "Chat updates are paused." : feed.busy ? "Loading Space Chat…" : "No matching messages on loaded pages."}
          </EmptyState>}
          {visible.map((row, index) => {
            const { msg, header, deliveries } = row;
            const decision = decisionLabel(msg);
            const { body, status, href, pr, sha } = header;
            const recipient = soleRecipient(deliveries);
            const destination = recipient?.task;
            const prose = messageProse(body, recipient, destination);
            const showDayDivider = index > 0 && messageDayKey(msg.createdAtMs) !== messageDayKey(visible[index - 1].msg.createdAtMs);
            return <div key={msg.id}>
              {showDayDivider && (
                <div className="chat-day-divider" role="separator">
                  <span>{dayDividerLabel(msg.createdAtMs)}</span>
                </div>
              )}
              <article className="chat-message" data-message={msg.id} data-status={status ?? undefined}
                aria-current={msg.id === activeHit || undefined}
                ref={msg.id === activeHit ? hit : msg.id === focusMessageId ? match : undefined} tabIndex={msg.id === focusMessageId ? -1 : undefined}>
                <ChatRouting row={row} onOpenTask={onOpenTask} />
                <div className="chat-summary">
                  {(pr || sha) && <div className="chat-verdict">
                    {href ? <a className="chat-pr" href={href} title={href} rel="noopener noreferrer" target="_blank">PR #{pr}</a>
                      : pr && <span className="chat-pr">PR #{pr}</span>}
                    {sha && commitChip(sha)}
                  </div>}
                  {prose && <ChatBody reveal={hitIds.has(msg.id)} markdown={prose} renderText={text => renderText(text, msg)} onToggle={() => { follow.current = false; }} />}
                  {msg.inInbox && (onOpenInbox ? <button className="chat-link" onClick={() => onOpenInbox(msg.id)}>{decision} ↗</button> : <span>{decision}</span>)}
                </div>
              </article>
            </div>;
          })}
        </FilterResults>
      </div>
      {!searching && pending > 0 && <button type="button" className="chat-latest" onClick={() => {
        const node = log.current;
        follow.current = true;
        resetPending();
        if (node) node.scrollTop = node.scrollHeight;
      }}>{pending} new {pending === 1 ? "message" : "messages"} · Jump to latest</button>}
    </div>
    {canPost && feed.ready && !feed.unavailable ? (
      <ChatComposer
        clientRef={clientRef}
        spaceId={spaceId}
        tasks={tasks}
        feed={feed}
        searchInputRef={searchInput}
        followRef={follow}
        resetPending={resetPending}
      />
    ) : !feed.connected ? (
      <div className="drawer-tools" role="status">Waiting for the Hub to reconnect. Chat updates are paused.</div>
    ) : !canPost && <div className="drawer-tools">Read only</div>}
  </WorkspaceDrawer>;
}

function ChatComposer({
  clientRef,
  spaceId,
  tasks,
  feed,
  searchInputRef,
  followRef,
  resetPending,
}: {
  clientRef: RefObject<HubClient | null>;
  spaceId?: string;
  tasks: DispatchState["tasks"];
  feed: ReturnType<typeof useSpaceFeed>;
  searchInputRef: RefObject<HTMLInputElement | null>;
  followRef: RefObject<boolean>;
  resetPending: () => void;
}) {
  const [entry, setEntry] = useState(() => spaceId ? draftBySpace.get(spaceId) : undefined);
  const draft = entry?.text ?? "";
  function setDraft(text: string, key = text.trim() === draft.trim() ? entry?.key : undefined) {
    const next = { text, key };
    setEntry(next);
    if (spaceId) {
      if (text) draftBySpace.set(spaceId, next);
      else draftBySpace.delete(spaceId);
    }
  }
  const suggestionsId = useId();
  const [mentionIndex, setMentionIndex] = useState(0);
  const [mentionDismissed, setMentionDismissed] = useState(false);
  const [sending, setSending] = useState(false);
  const composerLocked = sending || !feed.connected;
  const [error, setError] = useState("");
  const composer = useRef<HTMLTextAreaElement>(null);

  const targets = useMemo(() => mentionableTargets(tasks, spaceId), [spaceId, tasks]);
  const { query: mentionQuery, guard, hint } = useMemo(() => mentionPreview(draft), [draft]);
  const mentionCandidates = useMemo(
    () => mentionCandidatesOf(targets, mentionQuery, mentionDismissed || composerLocked),
    [targets, mentionQuery, mentionDismissed, composerLocked],
  );
  const activeIndex = mentionIndex < mentionCandidates.length ? mentionIndex : 0;
  const suggestion = mentionCandidates[activeIndex];
  const activeOption = suggestion ? `${suggestionsId}-${activeIndex}` : undefined;

  useLayoutEffect(() => {
    if (activeOption) document.getElementById(activeOption)?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [activeOption]);

  function applyMention(handle: string) {
    setDraft(applyMentionToDraft(draft, handle));
    setMentionDismissed(false);
    composer.current?.focus();
  }

  async function send() {
    const client = clientRef.current;
    const text = draft.trim();
    if (!client || !spaceId || !feed.ready || !text || guard || composerLocked) return;
    const key = entry?.key ?? `web-chat-${crypto.randomUUID()}`;
    setDraft(draft, key);
    setSending(true);
    setError("");
    try {
      const message = await client.postSpaceMessage(spaceId, { markdown: text }, key);
      if (!searchInputRef.current) followRef.current = true;
      resetPending();
      feed.merge([message]);
      if (draftBySpace.get(spaceId)?.key === key) setDraft("");
    } catch (err) { setError(describeHubError(err, "Could not send message.")); }
    finally { setSending(false); }
  }

  return (
    <form className="chat-composer" onSubmit={e => { e.preventDefault(); void send(); }}>
      {mentionCandidates.length > 0 && (
        <div className="chat-targets" id={suggestionsId} role="listbox" aria-label="Mention suggestions">
          {mentionCandidates.map((t, index) => (
            <button
              type="button"
              role="option"
              id={`${suggestionsId}-${index}`}
              tabIndex={-1}
              aria-selected={index === activeIndex}
              key={t.id}
              className="chat-link"
              title={`Insert @${t.handle} (${t.title})`}
              onClick={() => applyMention(t.handle)}
            >
              @{t.handle}
              {index === activeIndex && <Kbd decorative>Tab</Kbd>}
            </button>
          ))}
        </div>
      )}
      <textarea ref={composer} aria-label={`Message ${spaceId}`} rows={2} placeholder="Message this Space…" readOnly={composerLocked} value={draft}
        aria-autocomplete="list" aria-controls={suggestion ? suggestionsId : undefined} aria-activedescendant={activeOption}
        aria-keyshortcuts="Meta+Enter Control+Enter"
        onChange={e => { setMentionIndex(0); setMentionDismissed(false); setDraft(e.target.value); }}
        onKeyDown={e => {
          if (e.defaultPrevented || e.nativeEvent.isComposing || e.altKey || e.shiftKey) return;
          if ((e.metaKey || e.ctrlKey) && e.key === "Enter") { e.preventDefault(); if (!e.repeat) void send(); return; }
          if (!suggestion || !isPlainKey(e)) return;
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            setMentionDismissed(true);
            return;
          }
          // The suggestions describe only the trailing token, not text being edited earlier.
          if (e.currentTarget.selectionStart !== draft.length) return;
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            const count = mentionCandidates.length;
            setMentionIndex((activeIndex + (e.key === "ArrowDown" ? 1 : -1) + count) % count);
          } else if (e.key === "Tab" || e.key === "Enter") {
            e.preventDefault();
            applyMention(suggestion.handle);
          }
        }} />
      {(guard || error) && <p role="alert">{guard || error}</p>}
      <div className="drawer-tools"><span>{feed.connected ? hint : "Reconnecting…"}</span>
        <Button size="sm" type="submit" disabled={!!guard || composerLocked || !draft.trim()} aria-busy={sending}>
          <Send size={13} />{sending ? "Sending…" : "Send"}
        </Button></div>
    </form>
  );
}
