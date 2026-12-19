import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { MessageSquare, RefreshCw, Send } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { SpaceMessage, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { formatCompactDateTime } from "../../format";
import { isTaskTerminal } from "../../model/taskState";
import { workerLabel } from "../../model/workerPresence";
import { mentions, targetTask } from "../../model/chatTargets";
import { useDispatchFacts } from "../../state/DispatchContext";
import type { useSpaceFeed } from "../../state/useSpaceFeed";
import { WorkspaceDrawer } from "../workspace/WorkspaceDrawer";
import { MarkdownText } from "../taskDetail/MarkdownText";

interface Props {
  clientRef: RefObject<HubClient | null>;
  spaceId?: string;
  workers: readonly WorkerRecord[];
  canPost: boolean;
  feed: ReturnType<typeof useSpaceFeed>;
  fallbackRef: RefObject<HTMLButtonElement | null>;
  onOpenTask: (id: string) => void;
  onOpenInbox?: (id: string) => void;
  onClose: () => void;
}

export function SpaceChatWorkbench({ clientRef, spaceId, workers, canPost, feed, fallbackRef, onOpenTask, onOpenInbox, onClose }: Props) {
  const { tasks } = useDispatchFacts();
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
  }, [feed.messages]);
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
  function renderText(text: string, message: SpaceMessage) {
    return text.split(new RegExp(`(${mentions.source})`, "g")).map((part, i) => {
      if (i % 2 === 0 || !message.mentions.includes(part.slice(1))) return part;
      const task = targetTask(message, part.slice(1), targets);
      return task ? <button key={i} className="chat-link" title={task.title} onClick={() => onOpenTask(task.id)}>{part}</button>
        : <span key={i} className="chat-mention">{part}</span>;
    });
  }
  return <WorkspaceDrawer label="Space Chat" fallbackRef={fallbackRef} onClose={onClose}
    header={<h2><MessageSquare size={16} />Space Chat <small className="truncate">{spaceId}</small></h2>}
    actions={<button className="icon-button" aria-label="Refresh Space Chat" disabled={feed.busy || !spaceId} onClick={() => void feed.load()}><RefreshCw size={14} /></button>}>
    {feed.error && <p role="status" className="hub-empty-hint">{feed.error}</p>}
    <div className="chat-feed" role="log" aria-label={`Messages in ${spaceId ?? "Space"}`} ref={log}
      onScroll={e => { const n = e.currentTarget; follow.current = n.scrollHeight - n.scrollTop - n.clientHeight < 48; }}>
      <div>
        {feed.cursor && <button className="button button-sm" disabled={feed.busy} onClick={() => { follow.current = false; void feed.load(feed.cursor); }}>Load older messages</button>}
        {!feed.error && !feed.messages.length && <p className="hub-empty-hint">{!spaceId ? "Choose a Space." : !feed.ready ? "Loading Space Chat…" : "No messages in this Space yet."}</p>}
        {feed.messages.map(msg => {
          const task = tasks.find(t => t.id === msg.taskId && t.spaceId === spaceId);
          const worker = workers.find(w => w.workerId === msg.senderWorkerId);
          const sender = msg.senderKind === "admin" ? "Admin" : msg.senderKind === "owner" ? `Owner · ${worker ? workerLabel(worker) : msg.senderWorkerId ?? ""}` : task?.handle ? `@${task.handle}` : `#${msg.taskId?.slice(-6)}`;
          const decision = !msg.decision ? "In Inbox" : msg.answer ? "Decision answered" : msg.withdrawnAtMs ? "Decision withdrawn" : "Review decision";
          return <article key={msg.id} className="chat-message">
            <header>{task && !isTaskTerminal(task) ? <button className="chat-link truncate" title={task.title} onClick={() => onOpenTask(task.id)}>{sender}</button> : <strong>{sender}</strong>}
              <time>{formatCompactDateTime(msg.createdAtMs)}</time></header>
            <MarkdownText compactGitHubLinks markdown={msg.markdown} renderText={text => renderText(text, msg)} />
            {msg.inInbox && (onOpenInbox ? <button className="chat-link" onClick={() => onOpenInbox(msg.id)}>{decision} ↗</button> : <span>{decision}</span>)}
            {msg.deliveries.filter(d => d.outcome !== "inbox" || !msg.inInbox).map(d =>
              <span className="chat-receipt" key={d.target} data-outcome={d.outcome} title={d.requestId ?? undefined}>@{d.target} <span>{d.outcome.replaceAll("_", " ")}</span></span>)}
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
