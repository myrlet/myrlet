import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { BookOpen, ChevronDown, History, Maximize2, RefreshCw, X } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { DocumentRecord, DocumentRevision, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError } from "../../api/http";
import { formatCompactDateTime, formatTimestamp } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { lineDiff } from "../../model/lineDiff";
import { Dialog } from "../../shared/ui/Dialog";
import { DropdownMenu, MenuItem } from "../../shared/ui/DropdownMenu";
import { WorkspaceDrawer } from "../workspace/WorkspaceDrawer";
import { MarkdownText } from "../taskDetail/MarkdownText";
import { ResultSections } from "../taskDetail/ResultSections";

interface Props {
  clientRef: RefObject<HubClient | null>;
  spaceId?: string;
  initialId?: string;
  searchTerm?: string;
  workers: readonly WorkerRecord[];
  canManage: boolean;
  returnFocusRef?: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
  onCopyText: (label: string, text: string) => void;
}

export function DocumentsModal(props: Props) {
  const { spaceId } = props;
  const [tab, setTab] = useState(!spaceId || props.initialId === "hub:memory" ? "Hub memory"
    : props.initialId === `space:${spaceId}:memory` ? "Memory" : "Board");
  const [editing, setEditing] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [confirmClose, setConfirmClose] = useState(false);
  const [wide, setWide] = useState(false);
  const [version, refresh] = useState(0);
  const id = tab === "Hub memory" ? "hub:memory" : `space:${spaceId}:${tab.toLowerCase()}`;
  const requestClose = () => {
    if (dirty) {
      setConfirmClose(true);
      return;
    }
    props.onClose();
  };
  const discardAndClose = () => {
    setDirty(false);
    setEditing(false);
    setConfirmClose(false);
    props.onClose();
  };
  return <WorkspaceDrawer label="Board & Memory" className="docs-pane" fallbackRef={props.returnFocusRef} onClose={requestClose}
    header={<h2><BookOpen size={16} />Board &amp; Memory <small className="truncate">{tab !== "Hub memory" && spaceId}</small></h2>}
    actions={<>
      <button className="icon-button" aria-label="Wide reading" title="Wide reading" onClick={() => setWide(true)}><Maximize2 size={15} /></button>
      <button className="icon-button" aria-label="Refresh document" disabled={editing} onClick={() => refresh(v => v + 1)}><RefreshCw size={14} /></button>
    </>}>
    <div className="drawer-tools" role="group" aria-label="Document slots">
      {[...(spaceId ? ["Board", "Memory"] : []), "Hub memory"].map(name =>
        <button className="button button-sm button-ghost" key={name} disabled={editing} aria-pressed={tab === name} onClick={() => setTab(name)}>{name}</button>)}
    </div>
    <DocumentSlot key={`${id}-${version}`} {...props} id={id} setEditing={setEditing} onDirtyChange={setDirty}
      wide={wide} closeWide={() => setWide(false)} />
    {confirmClose && <Dialog label="Discard document draft" className="document-discard-dialog" onClose={() => setConfirmClose(false)}>
      <div className="hub-empty-hint">
        <strong>Discard unsaved changes?</strong>
        <span>Your draft will be lost if you close Board &amp; Memory.</span>
        <div className="drawer-tools">
          <button type="button" className="button button-sm" onClick={() => setConfirmClose(false)}>Keep editing</button>
          <button type="button" className="button button-sm button-danger" onClick={discardAndClose}>Discard &amp; close</button>
        </div>
      </div>
    </Dialog>}
  </WorkspaceDrawer>;
}

// The two readers render the same blocks, but tables and prose reflow at different widths.
function transferPosition(from: HTMLElement | null, to: HTMLElement | null) {
  if (!from || !to) return;
  if (from.scrollTop === 0) {
    to.scrollTop = 0;
    return;
  }
  const edge = from.getBoundingClientRect().top;
  const blocks = Array.from(from.querySelectorAll(".result-markdown > *"));
  const index = blocks.findIndex(block => block.getBoundingClientRect().bottom > edge);
  const target = to.querySelector(".result-markdown")?.children[index];
  if (!target) return;
  const source = blocks[index].getBoundingClientRect();
  const dest = target.getBoundingClientRect();
  const offset = source.top < edge ? (source.top - edge) * dest.height / source.height : source.top - edge;
  to.scrollTop += dest.top - to.getBoundingClientRect().top - offset;
}

function DocumentSlot({ clientRef, id, initialId, searchTerm, canManage, workers, onCopyText, setEditing, onDirtyChange, wide, closeWide }: Props & {
  id: string; setEditing: (editing: boolean) => void; onDirtyChange: (dirty: boolean) => void; wide: boolean; closeWide: () => void;
}) {
  const [doc, setDoc] = useState<DocumentRecord>();
  const [error, setError] = useState("");
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [preview, setPreview] = useState(false);
  const [history, showHistory] = useState(false);
  const [revisions, setRevisions] = useState<DocumentRevision[]>();
  const [prior, compare] = useState<DocumentRevision>();
  const readerScroll = useRef(0);
  const editorScroll = useRef(0);
  const reader = useRef<HTMLDivElement>(null);
  const editor = useRef<HTMLTextAreaElement>(null);
  const wideReader = useRef<HTMLDivElement>(null);
  const [sections, setSections] = useState<HTMLElement[]>([]);
  const located = useRef(false);
  const readerReady = useCallback((headings: HTMLElement[]) => {
    setSections(headings);
    if (located.current || !searchTerm || initialId !== id || !reader.current) return;
    located.current = true;
    const term = searchTerm.toLowerCase();
    const block = Array.from(reader.current.querySelectorAll<HTMLElement>("h1,h2,h3,h4,p,li,td,th,pre"))
      .find(node => node.textContent?.toLowerCase().includes(term));
    if (block) {
      block.tabIndex = -1;
      block.focus({ preventScroll: true });
      block.scrollIntoView?.({ block: "center", inline: "nearest" });
    }
  }, [id, initialId, searchTerm]);
  const [wideSections, setWideSections] = useState<HTMLElement[]>([]);
  const wideReady = useCallback((headings: HTMLElement[]) => {
    setWideSections(headings);
    transferPosition(reader.current, wideReader.current);
  }, []);
  function finishWide() {
    transferPosition(wideReader.current, reader.current);
    setWideSections([]);
    closeWide();
  }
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
    if (value !== null) editorScroll.current = reader.current?.scrollTop ?? 0;
    setDraft(value);
    setEditing(value !== null);
    setPreview(false);
    showHistory(false);
    setError("");
  };
  const togglePreview = () => {
    if (editor.current) {
      editorScroll.current = editor.current.scrollTop;
    }
    setPreview(value => !value);
  };
  const draftEditing = draft !== null;
  useLayoutEffect(() => {
    if (editor.current) editor.current.scrollTop = editorScroll.current;
    if (reader.current) reader.current.scrollTop = preview ? editorScroll.current : readerScroll.current;
  }, [draftEditing, preview, history]);
  const dirty = draft !== null && draft !== doc?.markdown;
  useEffect(() => onDirtyChange(dirty), [dirty, onDirtyChange]);
  const bytes = new TextEncoder().encode(draft ?? doc?.markdown ?? "").length;
  const save = async () => {
    if (!canManage || !client || !doc || draft === null || !dirty || saving || bytes > 65536) return;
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
  const byline = author?.kind === "admin" ? "Admin" : author && (worker ? workerLabel(worker) : `Worker ${author.workerId}`);
  const markdown = draft ?? doc?.markdown;
  const draftStatus = saving ? "Saving…" : dirty ? "Unsaved changes" : null;
  return <>
    {wide && <Dialog label="Wide reading" className="document-wide" onClose={finishWide}>
      <header className="drawer-tools">
        <strong className="truncate" title={id}>{id}</strong>
        {doc && <span>Revision {doc.revision}</span>}
        {draftStatus && <span className="docs-draft">{draftStatus}</span>}
        {wideSections.length > 1 && <ResultSections headings={wideSections} documentReader={wideReader} />}
        <button className="icon-button" aria-label="Close wide reading" onClick={finishWide}><X size={16} /></button>
      </header>
      <div className="docs-reader" ref={wideReader}>
        {!doc ? error || "Loading document…" : markdown
          ? <MarkdownText markdown={markdown} onCopyText={onCopyText} onSections={wideReady} />
          : <p className="text-muted">No content yet.</p>}
      </div>
    </Dialog>}
    {error && <div role="status" className="hub-empty-hint">{error}
      {draft !== null && <div><button className="button button-sm" onClick={() => onCopyText("draft", draft)}>Copy draft</button>
        <button className="button button-sm" onClick={() => { edit(null); setDoc(undefined); refresh(n => n + 1); }}>Discard &amp; reload</button></div>}
    </div>}
    {!doc ? !error && <p className="hub-empty-hint">Loading document…</p> : <>
      <div className="drawer-tools docs-meta">
        <div className="docs-info">
          <strong title={id}>Revision {doc.revision}</strong>
          {doc.updatedAtMs != null && <time title={formatTimestamp(doc.updatedAtMs)}> · {formatCompactDateTime(doc.updatedAtMs)}</time>}
          {draftStatus ? <span className="docs-draft" role="status">{draftStatus}</span> :
            byline && <span className="truncate" title={byline}>Updated by {byline}</span>}
        </div>
        {!history && (!draftEditing || preview) && markdown && sections.length > 1 &&
          <ResultSections headings={sections} documentReader={reader} />}
        {draft === null ? <>
          <button className="button button-sm button-ghost" aria-label="Revisions" title="Revisions" aria-pressed={history} onClick={() => { setRevisions(undefined); compare(undefined); showHistory(!history); }}><History size={13} /><span>Revisions</span></button>
          {!canManage ? <span>Read only</span> : !history && <button className="button button-sm" onClick={() => edit(doc.markdown)}>Edit</button>}
        </> : <button className="button button-sm" onClick={togglePreview}>{preview ? "Write" : "Preview"}</button>}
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
      </> : draft !== null && !preview ? (
        <textarea ref={editor} className="docs-editor mono" aria-label={`Edit ${id}`} disabled={saving || !canManage}
          value={draft} onChange={e => setDraft(e.target.value)} placeholder="Write Markdown…" />
      ) : (
        <div ref={reader} className="docs-reader" onScroll={e => { if (!preview) readerScroll.current = e.currentTarget.scrollTop; }}>
          {markdown ? <MarkdownText markdown={markdown} onCopyText={onCopyText} onSections={readerReady} /> : <p className="text-muted">No content yet.</p>}
        </div>
      )}
      {draft !== null && <div className="drawer-tools docs-footer">
        <span data-over={bytes > 65536 || undefined}>{bytes.toLocaleString()} / 65,536 bytes</span>
        <button className="button button-sm" disabled={saving} onClick={() => edit(null)}>Cancel</button>
        <button className="button button-primary button-sm" disabled={!canManage || saving || bytes > 65536 || !dirty} aria-busy={saving} onClick={save}>Save rev {doc.revision + 1}</button>
      </div>}
    </>}
  </>;
}
