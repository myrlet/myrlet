import "./documents.css";
import { EmptyState } from "../../shared/ui/EmptyState";
import { Button, IconButton } from "../../shared/ui/Button";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { BookOpen, History, Maximize2, Minimize2, RefreshCw } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { DocumentRecord, DocumentRevision, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError } from "../../api/http";
import { formatCompactDateTime, formatTimestamp } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { lineDiff } from "../../model/lineDiff";
import { Dialog } from "../../shared/ui/Dialog";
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
  onEditingChange?: (editing: boolean) => void;
  onFullscreenChange?: (fullscreen: boolean) => void;
  onCopyText: (label: string, text: string) => void;
}

export function DocumentsModal(props: Props) {
  const { spaceId } = props;
  const [tab, setTab] = useState(!spaceId || props.initialId === "hub:memory" ? "Hub memory"
    : props.initialId === `space:${spaceId}:memory` ? "Memory" : "Board");
  const [editing, setEditing] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [confirmClose, setConfirmClose] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const { onEditingChange, onFullscreenChange } = props;
  useEffect(() => {
    if (!editing) return;
    onEditingChange?.(true);
    return () => onEditingChange?.(false);
  }, [editing, onEditingChange]);
  useEffect(() => {
    onFullscreenChange?.(fullscreen);
    return () => onFullscreenChange?.(false);
  }, [fullscreen, onFullscreenChange]);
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
  return <WorkspaceDrawer guardClose={dirty} page={fullscreen} label="Board & Memory" className="docs-pane" fallbackRef={props.returnFocusRef} onClose={requestClose}
    header={<>
      <h2><BookOpen size={16} />Board &amp; Memory {tab !== "Hub memory" && <small className="truncate" title={spaceId}>{spaceId}</small>}</h2>
      <div className="drawer-tools" role="group" aria-label="Document slots">
        {[...(spaceId ? ["Board", "Memory"] : []), "Hub memory"].map(name =>
          <Button size="sm" variant="ghost" key={name} disabled={editing} aria-pressed={tab === name} onClick={() => setTab(name)}>{name}</Button>)}
      </div>
    </>}
    actions={<>
      <IconButton label={fullscreen ? "Exit fullscreen" : "Expand fullscreen"} onClick={() => setFullscreen(v => !v)}>
        {fullscreen ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
      </IconButton>
      <IconButton label="Refresh document" disabled={editing} onClick={() => refresh(v => v + 1)}><RefreshCw size={14} /></IconButton>
    </>}>
    <DocumentSlot key={`${id}-${version}`} {...props} id={id} setEditing={setEditing} onDirtyChange={setDirty} />
    {confirmClose && <Dialog label="Discard document draft" className="document-discard-dialog" onClose={() => setConfirmClose(false)}>
      <div className="hub-empty-hint">
        <strong>Discard unsaved changes?</strong>
        <span>Your draft will be lost if you close Board &amp; Memory.</span>
        <div className="drawer-tools">
          <Button size="sm" onClick={() => setConfirmClose(false)}>Keep editing</Button>
          <Button size="sm" variant="danger" onClick={discardAndClose}>Discard &amp; close</Button>
        </div>
      </div>
    </Dialog>}
  </WorkspaceDrawer>;
}

function DocumentSlot({ clientRef, id, initialId, searchTerm, canManage, workers, onCopyText, setEditing, onDirtyChange }: Props & {
  id: string; setEditing: (editing: boolean) => void; onDirtyChange: (dirty: boolean) => void;
}) {
  const [doc, setDoc] = useState<DocumentRecord>();
  const [error, setError] = useState("");
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmCancel, setConfirmCancel] = useState(false);
  const [preview, setPreview] = useState(false);
  const [history, showHistory] = useState(false);
  const [revisions, setRevisions] = useState<DocumentRevision[]>();
  const [prior, compare] = useState<DocumentRevision>();
  const [conflictDoc, setConflictDoc] = useState<DocumentRecord | null>(null);
  const readerScroll = useRef(0);
  const editorScroll = useRef(0);
  const reader = useRef<HTMLDivElement>(null);
  const editor = useRef<HTMLTextAreaElement>(null);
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
  const conflictDiff = useMemo(
    () => (conflictDoc && draft !== null ? lineDiff(conflictDoc.markdown, draft) : []),
    [conflictDoc, draft],
  );
  const edit = (value: string | null) => {
    if (value !== null) editorScroll.current = reader.current?.scrollTop ?? 0;
    setDraft(value);
    setConfirmCancel(false);
    setConflictDoc(null);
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
      setConflictDoc(null);
      edit(null);
    } catch (err) {
      if (err instanceof HubApiError && err.status === 409) {
        setError(`Revision conflict${err.revision != null ? ` · Hub rev ${err.revision}` : ""}. Review the diff or copy your draft before reloading.`);
        void client.getDocument(id).then(latest => {
          if (latest.id === id) setConflictDoc(latest);
        }).catch(() => undefined);
      } else {
        setError(describeHubError(err, "Could not save document."));
      }
    } finally { setSaving(false); }
  };
  const author = doc?.updatedBy;
  const worker = author?.kind === "worker" && workers.find(w => w.workerId === author.workerId);
  const byline = author?.kind === "admin" ? "Admin" : author && (worker ? workerLabel(worker) : `Worker ${author.workerId}`);
  const markdown = draft ?? doc?.markdown;
  const draftStatus = saving ? "Saving…" : dirty ? "Unsaved changes" : null;
  return <>
    {error && <div role="status" className="hub-empty-hint">{error}
      {draft !== null && <div><Button size="sm" onClick={() => onCopyText("draft", draft)}>Copy draft</Button>
        <Button size="sm" onClick={() => { edit(null); setDoc(undefined); refresh(n => n + 1); }}>Discard &amp; reload</Button></div>}
      {conflictDoc && conflictDiff.length > 0 && (
        <pre className="docs-diff mono" aria-label={`Conflict diff against Hub rev ${conflictDoc.revision}`}>
          {conflictDiff.map(({ kind, text }, i) => (
            <span key={i} data-change={kind}>
              {kind === "added" ? "+ " : kind === "removed" ? "− " : "  "}
              {text}{"\n"}
            </span>
          ))}
        </pre>
      )}
    </div>}
    {!doc ? !error && <EmptyState>Loading document…</EmptyState> : <>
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
          <Button size="sm" variant="ghost" aria-label="Revisions" title="Revisions" aria-pressed={history} onClick={() => { setRevisions(undefined); compare(undefined); showHistory(!history); }}><History size={13} /><span>Revisions</span></Button>
          {!canManage ? <span>Read only</span> : !history && <Button size="sm" onClick={() => edit(doc.markdown)}>Edit</Button>}
        </> : <Button size="sm" onClick={togglePreview}>{preview ? "Write" : "Preview"}</Button>}
      </div>
      {history ? <>
        {prior ? <>
          <ol className="docs-revisions" aria-label="Prior revisions">
            {revisions?.map(r => <li key={r.revision}>
              <button type="button" aria-pressed={r.revision === prior.revision}
                aria-label={`Compare revision ${r.revision} with revision ${doc.revision}`}
                onClick={() => compare(r)}>
                <span>rev {r.revision}</span>
                <time dateTime={new Date(r.savedAtMs).toISOString()} title={formatTimestamp(r.savedAtMs)}>
                  {formatCompactDateTime(r.savedAtMs)}
                </time>
                <span>{r.revision === prior.revision ? "Comparing" : "Compare"}</span>
              </button>
            </li>)}
          </ol>
          <div className="drawer-tools">
            <strong>rev {prior.revision} → rev {doc.revision}</strong>
            {canManage && <Button size="sm" variant="ghost" onClick={() => edit(prior.markdown)}>Restore as draft</Button>}
          </div>
          <pre key={prior.revision} className="docs-diff mono" tabIndex={0} aria-label="Changes from prior revision to current">{changes.map(({kind, text}, i) =>
            <span key={i} data-change={kind}>{kind === "added" ? "+ " : kind === "removed" ? "− " : "  "}{text}{"\n"}</span>)}</pre>
        </> : !error && <EmptyState>{revisions ? "No prior revisions." : "Loading revisions…"}</EmptyState>}
      </> : draft !== null && !preview ? (
        <textarea ref={editor} className="docs-editor mono" aria-label={`Edit ${id}`} disabled={saving || !canManage}
          value={draft} onChange={e => setDraft(e.target.value)}
          onKeyDown={e => {
            if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
              e.preventDefault();
              void save();
            }
          }}
          placeholder="Write Markdown…" />
      ) : (
        <div ref={reader} className="docs-reader" role="region" aria-label={`${id} content`} tabIndex={0} onScroll={e => { if (!preview) readerScroll.current = e.currentTarget.scrollTop; }}>
          {markdown ? <MarkdownText markdown={markdown} onCopyText={onCopyText} onSections={readerReady} /> : <p className="text-muted">No content yet.</p>}
        </div>
      )}
      {draft !== null && <div className="drawer-tools docs-footer">
        <span data-over={bytes > 65536 || undefined}>{bytes.toLocaleString()} / 65,536 bytes</span>
        {confirmCancel ? (
          <>
            <span className="docs-draft" role="status">Discard unsaved changes?</span>
            <Button size="sm" onClick={() => setConfirmCancel(false)}>Keep editing</Button>
            <Button size="sm" variant="danger" onClick={() => edit(null)}>Discard</Button>
          </>
        ) : (
          <>
            <Button size="sm" disabled={saving} onClick={() => { if (dirty) setConfirmCancel(true); else edit(null); }}>Cancel</Button>
            <Button variant="primary" size="sm" disabled={!canManage || saving || bytes > 65536 || !dirty} aria-busy={saving} onClick={save}>Save rev {doc.revision + 1}</Button>
          </>
        )}
      </div>}
    </>}
  </>;
}
