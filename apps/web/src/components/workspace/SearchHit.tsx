import { BookOpen, ListChecks, MessageSquare } from "lucide-react";
import type { SearchResult } from "../../api/types";
import { formatCompactDateTime, formatTimestamp } from "../../format";

export function SearchHit({ hit }: { hit: SearchResult }) {
  const Icon = hit.kind === "task" ? ListChecks : hit.kind === "message" ? MessageSquare : BookOpen;
  const kind = hit.kind === "task" ? "Task" : hit.kind === "message" ? "Space Chat"
    : hit.id === "hub:memory" ? "Hub memory" : hit.id.endsWith(":board") ? "Board" : "Memory";
  return <>
    <span className="finder-source"><Icon size={14} aria-hidden />{kind}</span>
    <span className="finder-excerpt">{hit.snippet.split(/<mark>(.*?)<\/mark>/gs).map((part, i) =>
      i % 2 ? <mark key={i}>{part}</mark> : part)}</span>
    <span className="finder-origin truncate" title={hit.id}>{hit.spaceId ?? "Hub"}{hit.kind === "task" && ` · ${hit.id.slice(-6)}`}</span>
    <time title={formatTimestamp(hit.timestampMs)}>{formatCompactDateTime(hit.timestampMs)}</time>
  </>;
}
