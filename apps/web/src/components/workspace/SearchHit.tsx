import { BookOpen, ListChecks, MessageSquare } from "lucide-react";
import type { SearchResult } from "../../api/types";
import { formatCompactDateTime, formatTimestamp } from "../../format";

export function SearchHit({ hit, archive }: { hit: SearchResult; archive?: boolean }) {
  const Icon = hit.kind === "task" ? ListChecks : hit.kind === "message" ? MessageSquare : BookOpen;
  const kind = hit.kind === "task" ? "Task" : hit.kind === "message" ? "Space Chat"
    : hit.id === "hub:memory" ? "Hub memory" : hit.id.endsWith(":board") ? "Board" : "Memory";
  const label = hit.kind !== "task" ? null : archive == null ? "Archive status unknown" : archive ? "Archived" : null;
  return <>
    <span className="finder-source"><Icon size={14} aria-hidden />{kind}</span>
    <span className="finder-match">
      <SearchExcerpt snippet={hit.snippet} />
      {label && <small className="text-muted">{label}</small>}
    </span>
    <span className="finder-origin truncate" title={hit.id}>{hit.spaceId ?? "Hub"}{hit.kind === "task" && ` · ${hit.id.slice(-6)}`}</span>
    <time title={formatTimestamp(hit.timestampMs)}>{formatCompactDateTime(hit.timestampMs)}</time>
  </>;
}

export function SearchExcerpt({ snippet }: { snippet: string }) {
  return <span className="finder-excerpt">{snippet.split(/<mark>(.*?)<\/mark>/gs).map((part, i) =>
      i % 2 ? <mark key={i}>{part}</mark> : part)}</span>;
}
