import { Button, IconButton } from "../../shared/ui/Button";
import "./chat.css";
import { EmptyState } from "../../shared/ui/EmptyState";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { ChevronDown, ChevronUp, MessageSquare, RefreshCw, Search, Send, X } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { SpaceMessage, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { formatCompactDateTime } from "../../format";
import { isTaskTerminal } from "../../model/taskState";
import { workerLabel } from "../../model/workerPresence";
import { chatTaskName, chatTarget, mentions } from "../../model/chatTargets";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { useDispatchFacts } from "../../state/DispatchContext";
import type { useSpaceFeed } from "../../state/useSpaceFeed";
import { WorkspaceDrawer } from "../workspace/WorkspaceDrawer";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { Kbd } from "../Kbd";
import { ChatBody } from "./ChatBody";
import { chatHeader } from "../../model/chatHeader";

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

const draftBySpace = new Map<string, string>();

export function SpaceChatWorkbench({ clientRef, spaceId, focusMessageId, workers, canPost, feed, fallbackRef, onCopyText, onOpenTask, onOpenInbox, onClose }: Props) {
  const { tasks } = useDispatchFacts();
  const taskById = useMemo(() => new Map(tasks.map(task => [task.id, task])), [tasks]);
  const workerById = useMemo(() => new Map(workers.map(worker => [worker.workerId, worker])), [workers]);
  const selected = useWorkspaceStore(state => state.locatedTaskId);
  const [filter, setFilter] = useState("All");
  const [participant, setParticipant] = useState<string | null>(null);
  const messages = useMemo(() => feed.messages.map(msg => {
    const task = msg.taskId ? taskById.get(msg.taskId) : undefined;
    const deliveries = msg.deliveries.map(d => ({ ...d, ...chatTarget(msg, d.target, tasks) }));
    const worker = msg.senderWorkerId ? workerById.get(msg.senderWorkerId) : undefined;
    const senderLabel = msg.senderKind === "admin" ? "Admin" : msg.senderKind === "owner" ? (worker ? `Owner · ${workerLabel(worker)}` : "Owner") : chatTaskName(task);
    return { msg, task, deliveries, senderLabel, header: chatHeader(msg.markdown) };
  }), [feed.messages, taskById, tasks, workerById]);
  const participants = useMemo(() => {
    const counts = new Map<string, number>();
    for (const m of messages) counts.set(m.senderLabel, (counts.get(m.senderLabel) ?? 0) + 1);
    return [...counts.entries()].sort((a, b) => b[1] - a[1]).slice(0, 6).map(([name]) => name);
  }, [messages]);
  const routes = useMemo(() => {
    const map = new Map<string, { from: string; to: string; id: string; pr?: string; status?: string }>();
    for (let n = messages.length - 1; n >= 0 && map.size < 3; n--) {
      const { task, deliveries, header } = messages[n];
      if (!task) continue;
      for (const d of deliveries) {
        if (map.size === 3) break;
        if (d.outcome !== "appended" || !d.task || isTaskTerminal(d.task)) continue;
        const key = `${task.id}/${d.task.id}`;
        if (!map.has(key)) map.set(key, { from: chatTaskName(task), to: d.label, id: d.task.id, pr: header.pr, status: d.task.status });
      }
    }
    return map;
  }, [messages]);
  const visible = useMemo(
    () => messages.filter(({ task, deliveries, header, senderLabel }) => {
      const okFilter = filter === "All" || (filter === "Handoffs"
        ? header.status || deliveries.some(d => d.outcome === "appended")
        : !!selected && (task?.id === selected || deliveries.some(d => d.task?.id === selected)));
      const okParticipant = !participant || senderLabel === participant;
      return okFilter && okParticipant;
    }),
    [messages, filter, selected, participant],
  );
  const [query, setQuery] = useState<string | null>(null);
  const searching = query !== null;
  const term = query?.trim().toLowerCase();
  const hits = useMemo(() => {
    if (!term) return [];
    // A bare GitHub URL is rendered as PR #123. Never match #1234 for #123.
    const number = /^(?:pr\s*#?|#)(\d+)$/.exec(term)?.[1];
    const pr = number && new RegExp(`(?:/pull/|#|pr\\s+)${number}(?!\\d)`, "i");
    return visible.filter(({ msg }) => pr ? pr.test(msg.markdown) : msg.markdown.toLowerCase().includes(term));
  }, [visible, term]);
  const [hitId, setHitId] = useState<string>();
  const hitIndex = Math.max(0, hits.findIndex(({ msg }) => msg.id === hitId));
  const activeHit = hits[hitIndex]?.msg.id;
  const hit = useRef<HTMLElement>(null);
  const seek = useRef(false);
  const searchButton = useRef<HTMLButtonElement>(null);
  const searchInput = useRef<HTMLInputElement>(null);
  const [draft, setDraftState] = useState(() => (spaceId ? draftBySpace.get(spaceId) ?? "" : ""));
  const setDraft = (next: string | ((current: string) => string)) => {
    setDraftState(current => {
      const value = typeof next === "function" ? next(current) : next;
      if (spaceId) {
        if (value) draftBySpace.set(spaceId, value);
        else draftBySpace.delete(spaceId);
      }
      return value;
    });
  };
  useEffect(() => {
    setDraftState(spaceId ? draftBySpace.get(spaceId) ?? "" : "");
  }, [spaceId]);
  const suggestionsId = useId();
  const [mentionIndex, setMentionIndex] = useState(0);
  const [mentionDismissed, setMentionDismissed] = useState(false);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  const [routesExpanded, setRoutesExpanded] = useState(false);
  const composer = useRef<HTMLTextAreaElement>(null);
  const log = useRef<HTMLDivElement>(null);
  const follow = useRef(!focusMessageId);
  const match = useRef<HTMLElement>(null);
  const [located, setLocated] = useState(!focusMessageId);
  const pages = useRef(new Set<string>());
  useEffect(() => {
    pages.current.clear();
    follow.current = !focusMessageId;
    setLocated(!focusMessageId);
  }, [focusMessageId]);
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
  const tail = useRef<string | undefined>(undefined);
  const [pending, setPending] = useState(0);
  const savedScroll = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (searching) searchInput.current?.focus({ preventScroll: true });
  }, [searching]);
  useLayoutEffect(() => {
    // A new match arriving during search must not move the reading position.
    if (activeHit) setHitId(activeHit);
    if (seek.current) hit.current?.scrollIntoView?.({ block: "center" });
    seek.current = false;
  }, [activeHit, query]);
  function moveHit(step: number) {
    if (hits.length < 2) return;
    seek.current = true;
    setHitId(hits[(hitIndex + step + hits.length) % hits.length].msg.id);
  }
  function closeSearch() {
    setQuery(null);
    setHitId(undefined);
    searchButton.current?.focus({ preventScroll: true });
  }
  const sendingKey = useRef<{ text: string; key: string } | null>(null);
  const targets = useMemo(
    () => tasks.filter(t => t.spaceId === spaceId && !isTaskTerminal(t)),
    [spaceId, tasks],
  );
  const mentionQuery = useMemo(() => {
    const m = /(?:^|\s)@([a-zA-Z0-9._:-]*)$/.exec(draft);
    return m ? m[1] : null;
  }, [draft]);
  const mentionCandidates = useMemo(() => {
    if (mentionQuery === null || mentionDismissed) return [];
    const q = mentionQuery.toLowerCase();
    return targets
      .filter((t): t is typeof t & { handle: string } => Boolean(t.handle))
      .filter(t => t.handle.toLowerCase().startsWith(q))
      .slice(0, 6);
  }, [targets, mentionQuery, mentionDismissed]);
  const activeIndex = mentionIndex < mentionCandidates.length ? mentionIndex : 0;
  const suggestion = mentionCandidates[activeIndex];
  const activeOption = suggestion ? `${suggestionsId}-${activeIndex}` : undefined;
  useLayoutEffect(() => {
    if (activeOption) document.getElementById(activeOption)?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [activeOption]);
  function applyMention(handle: string) {
    setDraft(current => current.replace(/(^|\s)@[a-zA-Z0-9._:-]*$/, `$1@${handle} `));
    setMentionDismissed(false);
    composer.current?.focus();
  }
  const names = new Set(draft.match(mentions));
  const guard = names.has("@all") ? "@all is disabled. Mention specific Tasks." : names.size > 5 ? "Mention at most 5 targets." : "";
  const filterKeyRef = useRef(`${filter}|${participant ?? ""}`);
  useLayoutEffect(() => {
    const node = log.current;
    if (!node) return;
    if (searching) return;
    if (savedScroll.current !== null) {
      if (!follow.current) node.scrollTop = savedScroll.current;
      savedScroll.current = null;
    }
    const nextFilterKey = `${filter}|${participant ?? ""}`;
    const nextTail = visible.at(-1)?.msg.id;
    const previousTail = tail.current;
    const filterChanged = filterKeyRef.current !== nextFilterKey;
    filterKeyRef.current = nextFilterKey;
    const advanced = !filterChanged && !!nextTail && !!previousTail && nextTail !== previousTail;
    if (advanced && !follow.current) {
      const previousIndex = visible.findIndex(item => item.msg.id === previousTail);
      const arrived = previousIndex >= 0 ? visible.length - previousIndex - 1 : 1;
      setPending(count => count + Math.max(1, arrived));
    } else if (filterChanged) {
      setPending(0);
    }
    tail.current = nextTail;
    const scroll = () => { if (follow.current) node.scrollTop = node.scrollHeight; };
    scroll();
    if (follow.current) setPending(0);
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(scroll);
    observer.observe(node.firstElementChild!);
    return () => observer.disconnect();
  }, [visible, filter, participant, searching]);
  async function send() {
    const client = clientRef.current;
    const text = draft.trim();
    if (!client || !spaceId || !canPost || !feed.ready || !text || guard || sending) return;
    if (sendingKey.current?.text !== text) sendingKey.current = { text, key: `web-chat-${crypto.randomUUID()}` };
    setSending(true);
    setError("");
    try {
      const message = await client.postSpaceMessage(spaceId, { markdown: text }, sendingKey.current.key);
      if (!searchInput.current) follow.current = true;
      setPending(0);
      feed.merge([message]);
      sendingKey.current = null;
      setDraft("");
    } catch (err) { setError(describeHubError(err, "Could not send message.")); }
    finally { setSending(false); }
  }
  function commitChip(sha: string) {
    return <button className="chat-sha" title={`Copy ${sha}`} aria-label={`Copy commit ${sha}`}
      onClick={() => onCopyText("commit SHA", sha)}>{sha.slice(0, 7)}</button>;
  }
  function renderText(text: string, message: SpaceMessage) {
    return text.split(new RegExp(`(${mentions.source})`, "g")).map((part, i) => {
      if (i % 2 === 0) return part.split(/(?<=\b(?:head|merge|commit) )([a-f0-9]{40})\b/i).map((token, j) =>
        j % 2 ? <span key={j}>{commitChip(token)}</span> : token);
      const target = part.slice(1);
      if (!message.mentions.includes(target) && !target.startsWith("task:")) return part;
      const { task, label } = chatTarget(message, target, tasks);
      return task ? <button key={i} className="chat-link" title={task.title} onClick={() => onOpenTask(task.id)}>{label}</button>
        : <span key={i} className="chat-mention">{label}</span>;
    });
  }
  return <WorkspaceDrawer label="Space Chat" fallbackRef={fallbackRef} onClose={onClose}
    header={<h2><MessageSquare size={16} />Space Chat <small className="truncate">{spaceId}</small></h2>}
    actions={<>
      <IconButton ref={searchButton} label="Search loaded messages" aria-expanded={searching}
        onClick={() => {
          if (searching) closeSearch();
          else {
            savedScroll.current = log.current?.scrollTop ?? 0;
            setQuery("");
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
      {["All", "Handoffs", "Selected task"].map(name => <button key={name} aria-pressed={filter === name}
        disabled={name === "Selected task" && !selected} onClick={() => { setLocated(true); if (!searching) follow.current = true; setFilter(name); }}>{name}</button>)}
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
        placeholder="Search loaded messages" value={query}
        onChange={event => {
          seek.current = true;
          setHitId(undefined);
          setQuery(event.target.value);
        }} />
      <span className="tabular" role="status">{!term ? "Loaded only" : hits.length
        ? `${hitIndex + 1} / ${hits.length}` : "No matches in loaded messages"}</span>
      <IconButton label="Previous match" disabled={hits.length < 2} onClick={() => moveHit(-1)}><ChevronUp size={14} /></IconButton>
      <IconButton label="Next match" disabled={hits.length < 2} onClick={() => moveHit(1)}><ChevronDown size={14} /></IconButton>
      <IconButton label="Close search" onClick={closeSearch}><X size={14} /></IconButton>
    </div>}
    <div className="chat-feed" role="log" aria-label={`Messages in ${spaceId ?? "Space"}`} ref={log}
      onScroll={e => {
        if (searching) return;
        const n = e.currentTarget;
        const atEnd = n.scrollHeight - n.scrollTop - n.clientHeight < 48;
        follow.current = atEnd;
        if (atEnd) setPending(0);
      }}>
      <div>
        {feed.cursor && <Button size="sm" disabled={!feed.connected || feed.busy} onClick={() => { follow.current = false; void feed.load(feed.cursor); }}>Load older messages</Button>}
        {!feed.error && !feed.messages.length && (feed.connected || feed.ready) && <EmptyState>{!spaceId ? "Choose a Space." : !feed.ready ? "Loading Space Chat…" : "No messages in this Space yet."}</EmptyState>}
        {!!messages.length && !visible.length && <EmptyState>No matching messages on loaded pages.</EmptyState>}
        {visible.map(({ msg, task, header, deliveries }, index) => {
          const worker = msg.senderWorkerId ? workerById.get(msg.senderWorkerId) : undefined;
          const sender = msg.senderKind === "admin" ? "Admin" : msg.senderKind === "owner" ? (worker ? `Owner · ${workerLabel(worker)}` : "Owner") : chatTaskName(task);
          const decision = !msg.decision ? "In Inbox" : msg.answer ? "Decision answered" : msg.withdrawnAtMs ? "Decision withdrawn" : "Review decision";
          const { body, status, label, href, pr, sha } = header;
          const recipient = deliveries.length === 1 ? deliveries[0] : undefined;
          const destination = recipient?.task;
          const prose = destination && recipient && body.startsWith(`@${recipient.target} `) ? body.slice(recipient.target.length + 2) : body;
          const timestamp = formatCompactDateTime(msg.createdAtMs);
          const dayKey = new Date(msg.createdAtMs).toDateString();
          const prevDayKey = index > 0 ? new Date(visible[index - 1].msg.createdAtMs).toDateString() : null;
          const showDayDivider = index > 0 && dayKey !== prevDayKey;
          return <div key={msg.id}>
            {showDayDivider && (
              <div className="chat-day-divider" role="separator">
                <span>{new Date(msg.createdAtMs).toLocaleDateString(undefined, { month: "short", day: "numeric" })}</span>
              </div>
            )}
            <article className="chat-message" data-status={status ?? undefined}
              aria-current={msg.id === activeHit || undefined}
              ref={msg.id === activeHit ? hit : msg.id === focusMessageId ? match : undefined} tabIndex={msg.id === focusMessageId ? -1 : undefined}>
              <header className="chat-msg-header">
                {task
                  ? <button className="chat-link chat-sender truncate" title={`${sender} · ${task.title}`} onClick={() => onOpenTask(task.id)}>{sender}</button>
                  : <strong className="chat-sender truncate" title={sender}>{sender}</strong>}
                {destination && recipient && <> → <button className="chat-link truncate" title={destination.title} aria-label={`Locate recipient ${recipient.label}`} onClick={() => onOpenTask(destination.id)}>{recipient.label}</button></>}
                <time title={timestamp} dateTime={new Date(msg.createdAtMs).toISOString()}>{timestamp.slice(-5)}</time>
              </header>
              {label && <div className="chat-verdict">
                <span className="chat-status" data-status={status}>{label}</span>
                {href ? <a className="chat-pr" href={href} title={href} rel="noopener noreferrer" target="_blank">PR #{pr}</a>
                  : pr && <span className="chat-pr">PR #{pr}</span>}
                {sha && commitChip(sha)}
              </div>}
              {prose && <ChatBody markdown={prose} renderText={text => renderText(text, msg)} onToggle={() => { follow.current = false; }} />}
              {msg.inInbox && (onOpenInbox ? <button className="chat-link" onClick={() => onOpenInbox(msg.id)}>{decision} ↗</button> : <span>{decision}</span>)}
              {deliveries.filter(d => (d.outcome !== "inbox" || !msg.inInbox) && (!destination || d !== recipient || d.outcome !== "appended")).map(d =>
                <span className="chat-receipt" key={d.target} data-outcome={d.outcome} title={d.task?.title}>{d.label} <span>{d.outcome.replaceAll("_", " ")}</span></span>)}
            </article>
          </div>;
        })}
      </div>
      {!searching && pending > 0 && <button type="button" className="chat-latest" onClick={() => {
        const node = log.current;
        follow.current = true;
        setPending(0);
        if (node) node.scrollTop = node.scrollHeight;
      }}>{pending} new {pending === 1 ? "message" : "messages"} · Jump to latest</button>}
    </div>
    {canPost && feed.ready && !feed.unavailable ? <form className="chat-composer" onSubmit={e => { e.preventDefault(); void send(); }}>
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
      {mentionCandidates.length === 0 && (
        <div className="chat-targets">{targets.filter(t => t.handle).map(t => <button type="button" key={t.id} className="chat-link" disabled={sending}
          title={`Mention ${t.title}`} onClick={() => { setDraft(d => `${d.trimEnd()}${d.trim() ? " " : ""}@${t.handle} `); composer.current?.focus(); }}>@{t.handle}</button>)}</div>
      )}
      <textarea ref={composer} aria-label={`Message ${spaceId}`} rows={2} placeholder="Message this Space…" disabled={sending} value={draft}
        aria-autocomplete="list" aria-controls={suggestion ? suggestionsId : undefined} aria-activedescendant={activeOption}
        aria-keyshortcuts="Meta+Enter Control+Enter"
        onChange={e => { setMentionIndex(0); setMentionDismissed(false); setDraft(e.target.value); }}
        onKeyDown={e => {
          if (e.defaultPrevented || e.nativeEvent.isComposing || e.altKey || e.shiftKey) return;
          if ((e.metaKey || e.ctrlKey) && e.key === "Enter") { e.preventDefault(); void send(); return; }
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
      <div className="drawer-tools"><span>{names.size ? `${names.size}/5 mentions · May wake Tasks` : "Admin · ⌘/Ctrl Enter"}</span>
        <Button size="sm" type="submit" disabled={!!guard || sending || !draft.trim()}><Send size={13} />Send</Button></div>
    </form> : !feed.connected ? (
      <div className="drawer-tools" role="status">Waiting for the Hub to reconnect. Chat updates are paused.</div>
    ) : !canPost && <div className="drawer-tools">Read only</div>}
  </WorkspaceDrawer>;
}
