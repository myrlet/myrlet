import { useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { MessageSquare, RefreshCw, Send } from "lucide-react";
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
import { ChatBody } from "./ChatBody";
import { chatHeader } from "../../model/chatHeader";

interface Props {
  clientRef: RefObject<HubClient | null>;
  spaceId?: string;
  workers: readonly WorkerRecord[];
  canPost: boolean;
  feed: ReturnType<typeof useSpaceFeed>;
  fallbackRef: RefObject<HTMLButtonElement | null>;
  onCopyText: (label: string, text: string) => void;
  onOpenTask: (id: string) => void;
  onOpenInbox?: (id: string) => void;
  onClose: () => void;
}

export function SpaceChatWorkbench({ clientRef, spaceId, workers, canPost, feed, fallbackRef, onCopyText, onOpenTask, onOpenInbox, onClose }: Props) {
  const { tasks } = useDispatchFacts();
  const selected = useWorkspaceStore(state => state.locatedTaskId);
  const [filter, setFilter] = useState("All");
  const messages = useMemo(() => feed.messages.map(msg => {
    const task = tasks.find(t => t.id === msg.taskId && t.spaceId === msg.spaceId);
    const deliveries = msg.deliveries.map(d => ({ ...d, ...chatTarget(msg, d.target, tasks) }));
    return { msg, task, deliveries, header: chatHeader(msg.markdown) };
  }), [feed.messages, tasks]);
  const routes = new Map<string, { from: string; to: string; id: string; pr?: string; status?: string }>();
  for (let n = messages.length - 1; n >= 0 && routes.size < 3; n--) {
    const { task, deliveries, header } = messages[n];
    if (!task) continue;
    for (const d of deliveries) {
      if (routes.size === 3) break;
      if (d.outcome !== "appended" || !d.task || isTaskTerminal(d.task)) continue;
      const key = `${task.id}/${d.task.id}`;
      if (!routes.has(key)) routes.set(key, { from: chatTaskName(task), to: d.label, id: d.task.id, pr: header.pr, status: d.task.status });
    }
  }
  const visible = messages.filter(({ task, deliveries, header }) => filter === "All" || (filter === "Handoffs"
    ? header.status || deliveries.some(d => d.outcome === "appended")
    : !!selected && (task?.id === selected || deliveries.some(d => d.task?.id === selected))));
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  const composer = useRef<HTMLTextAreaElement>(null);
  const log = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const sendingKey = useRef<{ text: string; key: string } | null>(null);
  const targets = tasks.filter(t => t.spaceId === spaceId && t.kind === "execution" && !isTaskTerminal(t));
  const names = new Set(draft.match(mentions));
  const guard = names.has("@all") ? "@all is disabled. Mention specific Tasks." : names.size > 5 ? "Mention at most 5 targets." : "";
  useLayoutEffect(() => {
    const node = log.current;
    if (!node) return;
    const scroll = () => { if (follow.current) node.scrollTop = node.scrollHeight; };
    scroll();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(scroll);
    observer.observe(node.firstElementChild!);
    return () => observer.disconnect();
  }, [feed.messages, filter]);
  async function send() {
    const client = clientRef.current;
    const text = draft.trim();
    if (!client || !spaceId || !canPost || !feed.ready || !text || guard || sending) return;
    if (sendingKey.current?.text !== text) sendingKey.current = { text, key: `web-chat-${crypto.randomUUID()}` };
    setSending(true);
    setError("");
    try {
      const message = await client.postSpaceMessage(spaceId, { markdown: text }, sendingKey.current.key);
      follow.current = true;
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
    actions={<button className="icon-button" aria-label="Refresh Space Chat" disabled={feed.busy || !spaceId} onClick={() => void feed.load()}><RefreshCw size={14} /></button>}>
    {feed.error && <p role="status" className="hub-empty-hint">{feed.error}</p>}
    {!!routes.size && <nav className="chat-routes" aria-label="Recent handoffs">
      {[...routes].map(([key, route]) => <button key={key} data-status={route.status} onClick={() => onOpenTask(route.id)} aria-pressed={route.id === selected}>
        <span>{route.from}</span> → <strong>{route.to}</strong>{route.pr && <small>PR #{route.pr}</small>}
      </button>)}
    </nav>}
    {!!messages.length && <div className="chat-filters" role="group" aria-label="Filter messages">
      {["All", "Handoffs", "Selected task"].map(name => <button key={name} aria-pressed={filter === name}
        disabled={name === "Selected task" && !selected} onClick={() => { follow.current = true; setFilter(name); }}>{name}</button>)}
    </div>}
    <div className="chat-feed" role="log" aria-label={`Messages in ${spaceId ?? "Space"}`} ref={log}
      onScroll={e => { const n = e.currentTarget; follow.current = n.scrollHeight - n.scrollTop - n.clientHeight < 48; }}>
      <div>
        {feed.cursor && <button className="button button-sm" disabled={feed.busy} onClick={() => { follow.current = false; void feed.load(feed.cursor); }}>Load older messages</button>}
        {!feed.error && !feed.messages.length && <p className="hub-empty-hint">{!spaceId ? "Choose a Space." : !feed.ready ? "Loading Space Chat…" : "No messages in this Space yet."}</p>}
        {!!messages.length && !visible.length && <p className="hub-empty-hint">No matching messages on loaded pages.</p>}
        {visible.map(({ msg, task, header, deliveries }) => {
          const worker = workers.find(w => w.workerId === msg.senderWorkerId);
          const sender = msg.senderKind === "admin" ? "Admin" : msg.senderKind === "owner" ? (worker ? `Owner · ${workerLabel(worker)}` : "Owner") : chatTaskName(task);
          const decision = !msg.decision ? "In Inbox" : msg.answer ? "Decision answered" : msg.withdrawnAtMs ? "Decision withdrawn" : "Review decision";
          const { body, status, label, href, pr, sha } = header;
          const recipient = deliveries.length === 1 ? deliveries[0] : undefined;
          const destination = recipient?.task;
          const prose = destination && recipient && body.startsWith(`@${recipient.target} `) ? body.slice(recipient.target.length + 2) : body;
          const timestamp = formatCompactDateTime(msg.createdAtMs);
          return <article key={msg.id} className="chat-message" data-status={status ?? undefined}>
            <header className="chat-msg-header">
              {task && !isTaskTerminal(task)
                ? <button className="chat-link chat-sender truncate" title={`${sender} · ${task.title}`} onClick={() => onOpenTask(task.id)}>{sender}</button>
                : <strong className="chat-sender truncate" title={sender}>{sender}</strong>}
              {destination && recipient && <> → <button className="chat-link" aria-label={`Locate recipient ${recipient.label}`} onClick={() => onOpenTask(destination.id)}>{recipient.label}</button></>}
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
          </article>;
        })}
      </div>
    </div>
    {canPost && feed.ready && !feed.unavailable ? <form className="chat-composer" onSubmit={e => { e.preventDefault(); void send(); }}>
      <div className="chat-targets">{targets.filter(t => t.handle).map(t => <button type="button" key={t.id} className="chat-link" disabled={sending}
        title={`Mention ${t.title}`} onClick={() => { setDraft(d => `${d.trimEnd()}${d.trim() ? " " : ""}@${t.handle} `); composer.current?.focus(); }}>@{t.handle}</button>)}</div>
      <textarea ref={composer} aria-label={`Message ${spaceId}`} rows={2} placeholder="Message this Space…" disabled={sending} value={draft}
        onChange={e => setDraft(e.target.value)} onKeyDown={e => { if ((e.metaKey || e.ctrlKey) && e.key === "Enter") { e.preventDefault(); void send(); } }} />
      {(guard || error) && <p role="alert">{guard || error}</p>}
      <div className="drawer-tools"><span>{names.size ? `${names.size}/5 mentions · May wake Tasks` : "Admin · ⌘/Ctrl Enter"}</span>
        <button className="button button-sm" type="submit" disabled={!!guard || sending || !draft.trim()}><Send size={13} />Send</button></div>
    </form> : !canPost && <div className="drawer-tools">Read only</div>}
  </WorkspaceDrawer>;
}
