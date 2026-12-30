import { SquareMinus } from "lucide-react";
import { formatCompactDateTime } from "../../format";
import type { ChatRow } from "./chatModel";

function Connector({ count }: { count: number }) {
  const fork = count > 1;
  const height = fork ? 40 : 18;
  return <svg className="chat-connector" aria-hidden="true" width="36" height={height} viewBox={`0 0 36 ${height}`}
    fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
    <circle cx="4" cy={height / 2} r="2.25" />
    <path d={fork ? "M7 20h4c7 0 4-15 12-15h10m-5-4 5 4-5 4M11 20c7 0 4 15 12 15h10m-5-4 5 4-5 4"
      : count ? "M7 9h26m-5-5 5 5-5 5" : "M7 9h19m0-6v12"} />
  </svg>;
}

export function ChatRouting({ row, onOpenTask }: { row: ChatRow; onOpenTask: (id: string) => void }) {
  const { msg, senderLabel, task, deliveries, header: { label, status } } = row;
  const timestamp = formatCompactDateTime(msg.createdAtMs);
  return <header className="chat-msg-header">
    <time title={timestamp} dateTime={new Date(msg.createdAtMs).toISOString()}>{timestamp.slice(-5)}</time>
    {task
      ? <button className="chat-link chat-sender" title={`${senderLabel} · ${task.title}`} onClick={() => onOpenTask(task.id)}>{senderLabel}</button>
      : <strong className="chat-sender">{senderLabel}</strong>}
    <Connector count={deliveries.length} />
    <div className="chat-targets-list">
      {deliveries.map(({ target, task: to, label: name, outcome }) => (
        <div className="chat-delivery" key={target}>
          {to ? <button className="chat-link" title={to.title} aria-label={`Locate recipient ${name}`} onClick={() => onOpenTask(to.id)}>{name}</button>
            : <span>{target.startsWith("task:") ? `@${target}` : name}</span>}
          <span className="chat-receipt" data-outcome={outcome}>
            <span className="visually-hidden">Hub receipt: </span>
            {outcome === "rejected" ? <><SquareMinus size={14} aria-hidden />Rejected</> : outcome.replaceAll("_", " ")}
          </span>
        </div>
      ))}
      {!deliveries.length && <span className="chat-receipt">No delivery</span>}
    </div>
    {label && <span className="chat-status" data-status={status}><span className="visually-hidden">Author tag: </span>{label}</span>}
  </header>;
}
