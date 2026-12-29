import { useEffect, useMemo, useState } from "react";
import type { HubClient } from "../../api/client";
import { describeHubError } from "../../api/errors";
import type { DocumentRecord, DocumentRevision } from "../../api/types";
import { formatCompactDateTime, formatTimestamp } from "../../format";
import { lineDiff } from "../../model/lineDiff";
import { Button } from "../../shared/ui/Button";
import { EmptyState } from "../../shared/ui/EmptyState";

function DocumentDiff({ before, after, label, conflict = false }: {
  before: string; after: string; label: string; conflict?: boolean;
}) {
  const changes = useMemo(() => lineDiff(before, after), [before, after]);
  if (conflict && !changes.length) return null;
  return <pre className="docs-diff mono" tabIndex={0} aria-label={label}>
    {changes.map(({ kind, text }, i) => (
      <span key={i} data-change={kind}>
        <span>{kind === "added" ? "+ " : kind === "removed" ? "− " : "  "}</span>{text}{"\n"}
      </span>
    ))}
  </pre>;
}

/** The optional comparison belongs to this conflict, never to a later draft or retry. */
export function ConflictDiff({ client, id, draft }: { client: HubClient; id: string; draft: string }) {
  const [latest, setLatest] = useState<DocumentRecord>();
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    void client.getDocument(id, signal).then(doc => {
      if (!signal.aborted && doc.id === id) setLatest(doc);
    }).catch(() => { /* The conflict and draft remain visible without a comparison. */ });
    return () => controller.abort();
  }, [client, id]);
  return latest && <DocumentDiff before={latest.markdown} after={draft} conflict
    label={`Conflict diff against Hub rev ${latest.revision}`} />;
}

export function DocumentHistory({ client, doc, onRestore }: {
  client: HubClient;
  doc: DocumentRecord;
  onRestore?: (markdown: string) => void;
}) {
  const [revisions, setRevisions] = useState<DocumentRevision[]>();
  const [selection, select] = useState<number>();
  const [error, setError] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    void client.listDocumentRevisions(doc.id, undefined, signal).then(page => {
      if (!signal.aborted) setRevisions(page.revisions);
    }).catch(err => {
      if (!signal.aborted) setError(describeHubError(err, "Revisions unavailable."));
    });
    return () => controller.abort();
  }, [client, doc.id]);
  if (error) return <div role="status" className="hub-empty-hint">{error}</div>;
  if (!revisions) return <EmptyState>Loading revisions…</EmptyState>;
  const prior = revisions.find(r => r.revision === selection) ?? revisions[0];
  if (!prior) return <EmptyState>No prior revisions.</EmptyState>;
  return <>
    <ol className="docs-revisions" aria-label="Prior revisions">
      {revisions.map(r => <li key={r.revision}>
        <button type="button" aria-pressed={r.revision === prior.revision}
          aria-label={`Compare revision ${r.revision} with revision ${doc.revision}`}
          onClick={() => select(r.revision)}>
          <span>rev {r.revision}</span>
          <time dateTime={new Date(r.savedAtMs).toISOString()} title={formatTimestamp(r.savedAtMs)}>
            {formatCompactDateTime(r.savedAtMs)}
          </time>
          <span>{r.revision === prior.revision ? "Comparing" : "Compare"}</span>
        </button>
      </li>)}
    </ol>
    <div className="drawer-tools docs-compare">
      <strong>r{prior.revision} → r{doc.revision}</strong>
      {onRestore && <Button size="sm" variant="ghost" onClick={() => onRestore(prior.markdown)}>Restore as draft</Button>}
    </div>
    <DocumentDiff key={prior.revision} before={prior.markdown} after={doc.markdown} label="Changes from prior revision to current" />
  </>;
}
