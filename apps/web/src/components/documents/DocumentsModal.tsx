import { useEffect, useMemo, useState, type RefObject } from "react";
import { BookOpen, ChevronDown, History, Maximize2, RefreshCw, X } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { DocumentRecord, DocumentRevision, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError } from "../../api/http";
import { formatCompactDateTime } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { lineDiff } from "../../model/lineDiff";
import { Dialog } from "../../shared/ui/Dialog";
import { DropdownMenu, MenuItem } from "../../shared/ui/DropdownMenu";
import { WorkspaceDrawer } from "../workspace/WorkspaceDrawer";
import { MarkdownText } from "../taskDetail/MarkdownText";

interface Props {
  clientRef: RefObject<HubClient | null>;
  spaceId?: string;
  workers: readonly WorkerRecord[];
  canManage: boolean;
  returnFocusRef?: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
  onCopyText: (label: string, text: string) => void;
}

export function DocumentsModal(props: Props) {
  const { spaceId } = props;
  const [tab, setTab] = useState(spaceId ? "Board" : "Hub memory");
  const [editing, setEditing] = useState(false);
  const [wide, setWide] = useState(false);
  const [version, refresh] = useState(0);
  const id = tab === "Hub memory" ? "hub:memory" : `space:${spaceId}:${tab.toLowerCase()}`;
  return <WorkspaceDrawer label="Board & Memory" className="docs-pane" fallbackRef={props.returnFocusRef} onClose={props.onClose}
    header={<h2><BookOpen size={16} />Board &amp; Memory <small className="truncate">{spaceId}</small></h2>}
    actions={<>
      <button className="icon-button" aria-label="Wide reading" title="Wide reading" onClick={() => setWide(true)}><Maximize2 size={15} /></button>
      <button className="icon-button" aria-label="Refresh document" disabled={editing} onClick={() => refresh(v => v + 1)}><RefreshCw size={14} /></button>
    </>}>
    <div className="drawer-tools" role="group" aria-label="Document slots">
      {[...(spaceId ? ["Board", "Memory"] : []), "Hub memory"].map(name =>
        <button className="button button-sm button-ghost" key={name} disabled={editing} aria-pressed={tab === name} onClick={() => setTab(name)}>{name}</button>)}
    </div>
    <DocumentSlot key={`${id}-${version}`} {...props} id={id} setEditing={setEditing} wide={wide} closeWide={() => setWide(false)} />
  </WorkspaceDrawer>;
}

function DocumentSlot({ clientRef, id, canManage, workers, onCopyText, setEditing, wide, closeWide }: Props & {
  id: string; setEditing: (editing: boolean) => void; wide: boolean; closeWide: () => void;
}) {
  const [doc, setDoc] = useState<DocumentRecord>();
  const [error, setError] = useState("");
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [preview, setPreview] = useState(false);
  const [history, showHistory] = useState(false);
  const [revisions, setRevisions] = useState<DocumentRevision[]>();
  const [prior, compare] = useState<DocumentRevision>();
  const [reload, refresh] = useState(0);
  const client = clientRef.current;
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setError("");
    if (history) {
      client?.listDocumentRevisions(id, undefined, signal).then(page => {
        if (signal.aborted) return;
        setRevisions(page.revisions);
        compare(page.revisions[0]);
      }).catch(err => { if (!signal.aborted) setError(describeHubError(err, "Revisions unavailable.")); });
    } else if (!doc) {
      client?.getDocument(id, signal).then(next => {
        if (!signal.aborted && next.id === id) setDoc(next);
      }).catch(err => {
        if (!signal.aborted) setError(err instanceof HubApiError && err.status === 404
          ? "This document is unavailable on this Hub or the Space no longer exists." : describeHubError(err, "Could not load document."));
      });
    }
    return () => controller.abort();
  }, [client, id, history, doc, reload]);
  const changes = useMemo(() => prior && doc ? lineDiff(prior.markdown, doc.markdown) : [], [prior, doc]);
  const edit = (value: string | null) => {
    setDraft(value);
    setEditing(value !== null);
    setPreview(false);
    showHistory(false);
    setError("");
  };
  const bytes = new TextEncoder().encode(draft ?? doc?.markdown ?? "").length;
  const save = async () => {
    if (!canManage || !client || !doc || draft === null || saving || bytes > 65536) return;
    setSaving(true);
    try {
      const saved = await client.putDocument(id, { markdown: draft, expectedRevision: doc.revision });
      setDoc(saved);
      edit(null);
    } catch (err) {
      setError(err instanceof HubApiError && err.status === 409
        ? `Revision conflict${err.revision != null ? ` · Hub rev ${err.revision}` : ""}. Copy your draft before reloading.`
        : describeHubError(err, "Could not save document."));
    } finally { setSaving(false); }
  };
  const author = doc?.updatedBy;
  const worker = author?.kind === "worker" && workers.find(w => w.workerId === author.workerId);
  return <>
    {wide && <Dialog label="Wide reading" className="document-wide" onClose={closeWide}>
      <header className="drawer-tools"><strong>{id}</strong><span className="header-spacer" />
        <button className="icon-button" aria-label="Close wide reading" onClick={closeWide}><X size={16} /></button>
      </header>
      <div className="docs-reader">{doc ? <MarkdownText markdown={draft ?? doc.markdown} onCopyText={onCopyText} /> : error || "Loading document…"}</div>
    </Dialog>}
    {error && <div role="status" className="hub-empty-hint">{error}
      {draft !== null && <div><button className="button button-sm" onClick={() => onCopyText("draft", draft)}>Copy draft</button>
        <button className="button button-sm" onClick={() => { edit(null); setDoc(undefined); refresh(n => n + 1); }}>Discard &amp; reload</button></div>}
    </div>}
    {!doc ? !error && <p className="hub-empty-hint">Loading document…</p> : <>
      <div className="drawer-tools docs-meta">
        <span title={id}>rev {doc.revision}</span>
        {doc.updatedAtMs && <span className="truncate" title={worker ? workerLabel(worker) : author?.kind}>{formatCompactDateTime(doc.updatedAtMs)}</span>}
        <span className="header-spacer" />
        {draft === null ? <>
          <button className="button button-sm button-ghost" aria-pressed={history} onClick={() => { setRevisions(undefined); compare(undefined); showHistory(!history); }}><History size={13} />Revisions</button>
          {!canManage ? <span>Read only</span> : !history && <button className="button button-sm" onClick={() => edit(doc.markdown)}>Edit</button>}
        </> : <button className="button button-sm" onClick={() => setPreview(!preview)}>{preview ? "Write" : "Preview"}</button>}
      </div>
      {history ? <>
        {prior ? <>
          <div className="drawer-tools">
            <DropdownMenu label="Prior revisions" align="start" trigger={<button className="button button-sm">rev {prior.revision} → rev {doc.revision} <ChevronDown size={12} /></button>}>
              {revisions?.map(r => <MenuItem className="settings-menu-item" key={r.revision} onClick={() => compare(r)}>rev {r.revision} · {formatCompactDateTime(r.savedAtMs)}</MenuItem>)}
            </DropdownMenu>
            {canManage && <button className="button button-sm button-ghost" onClick={() => edit(prior.markdown)}>Restore as draft</button>}
          </div>
          <pre className="docs-diff mono" aria-label="Changes from prior revision to current">{changes.map(({kind, text}, i) =>
            <span key={i} data-change={kind}>{kind === "added" ? "+ " : kind === "removed" ? "− " : "  "}{text}{"\n"}</span>)}</pre>
        </> : !error && <p className="hub-empty-hint">{revisions ? "No prior revisions." : "Loading revisions…"}</p>}
      </> : draft !== null && !preview ? <textarea className="docs-editor mono" aria-label={`Edit ${id}`} disabled={saving || !canManage}
        value={draft} onChange={e => setDraft(e.target.value)} placeholder="Write Markdown…" /> :
        <div className="docs-reader">{(draft ?? doc.markdown) ? <MarkdownText markdown={draft ?? doc.markdown} onCopyText={onCopyText} /> : <p className="text-muted">No content yet.</p>}</div>}
      {draft !== null && <div className="drawer-tools docs-meta">
        <span role="status">{bytes.toLocaleString()} / 65,536 bytes</span>
        <button className="button button-sm" disabled={saving} onClick={() => edit(null)}>Cancel</button>
        <button className="button button-sm" disabled={!canManage || saving || bytes > 65536 || draft === doc.markdown} onClick={save}>Save rev {doc.revision + 1}</button>
      </div>}
    </>}
  </>;
}
