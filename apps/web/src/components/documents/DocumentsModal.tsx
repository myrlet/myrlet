import "./documents.css";
import { EmptyState } from "../../shared/ui/EmptyState";
import { Button, IconButton } from "../../shared/ui/Button";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { History, PanelLeft, RefreshCw } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { DocumentRecord, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError } from "../../api/http";
import { formatCompactDateTime, formatTimestamp } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { useInlineConfirmation } from "../../shared/ui/useInlineConfirmation";
import { ConflictDiff, DocumentHistory } from "./DocumentHistory";
import { Dialog } from "../../shared/ui/Dialog";
import { isPlainKey } from "../../shared/ui/isPlainKey";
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
  const positions = useRef(new Map<string, ReadingPosition>());
  const editButton = useRef<HTMLButtonElement>(null);
  const historyButton = useRef<HTMLButtonElement>(null);
  const { onEditingChange, onFullscreenChange } = props;
  useEffect(() => {
    if (!editing) return;
    onEditingChange?.(true);
    return () => onEditingChange?.(false);
  }, [editing, onEditingChange]);
  useLayoutEffect(() => {
    onFullscreenChange?.(true);
    return () => onFullscreenChange?.(false);
  }, [onFullscreenChange]);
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
    requestAnimationFrame(() => {
      const candidate = props.returnFocusRef?.current;
      const target = candidate?.isConnected && candidate.checkVisibility?.() !== false
        ? candidate
        : document.querySelector<HTMLElement>(".workspace-settings-trigger");
      target?.focus({ preventScroll: true });
    });
  };
  return <WorkspaceDrawer guardClose={dirty} page
    onKeyDown={event => {
      if (!isPlainKey(event) || event.repeat || editing ||
          (event.target as HTMLElement).closest('input,textarea,select,[contenteditable], [role="menu"]')) return;
      const key = event.key.toLowerCase();
      const button = key === "h" ? historyButton.current : key === "e" ? editButton.current : null;
      if (button) {
        event.preventDefault();
        button.click();
      }
    }} label="Board & Memory" className="docs-pane" fallbackRef={props.returnFocusRef} onClose={requestClose}
    header={
      <div className="drawer-tools" role="group" aria-label="Document slots">
        {[...(spaceId ? ["Board", "Memory"] : []), "Hub memory"].map(name =>
          <Button size="sm" variant="ghost" key={name} disabled={editing} aria-pressed={tab === name} onClick={() => setTab(name)}>{name}</Button>)}
      </div>
    }
    actions={<>
      {tab !== "Hub memory" && <span className="docs-space truncate" title={spaceId}>{spaceId}</span>}
      <IconButton label="Refresh document" disabled={editing} onClick={() => refresh(v => v + 1)}><RefreshCw size={14} /></IconButton>
    </>}>
    <DocumentSlot key={`${id}-${version}`} {...props} id={id} positions={positions} forceRefresh={version > 0}
      editButton={editButton} historyButton={historyButton} setEditing={setEditing} onDirtyChange={setDirty} />
    {confirmClose && <Dialog label="Discard document draft" className="dialog-panel document-discard-dialog" onClose={() => setConfirmClose(false)}>
      <div className="hub-empty-hint">
        <strong>Discard unsaved changes?</strong>
        <span>Your draft will be lost if you close Board &amp; Memory.</span>
        <div className="drawer-tools discard-actions">
          <Button size="sm" onClick={() => setConfirmClose(false)}>Keep editing</Button>
          <Button size="sm" variant="danger" onClick={discardAndClose}>Discard &amp; close</Button>
        </div>
      </div>
    </Dialog>}
  </WorkspaceDrawer>;
}

type ReadingPosition = { top: number; heading?: string; delta?: number };

const docSessionCache = new WeakMap<HubClient, Map<string, DocumentRecord>>();

function cachedDocFor(client: HubClient | null, id: string): DocumentRecord | undefined {
  return client ? docSessionCache.get(client)?.get(id) : undefined;
}

function storeCachedDoc(client: HubClient | null, doc: DocumentRecord) {
  if (!client) return;
  let map = docSessionCache.get(client);
  if (!map) {
    map = new Map();
    docSessionCache.set(client, map);
  }
  map.set(doc.id, doc);
}

function DocumentSlot({ positions, editButton, historyButton, clientRef, id, initialId, searchTerm, canManage, workers, onCopyText, setEditing, onDirtyChange, forceRefresh }: Props & {
  positions: RefObject<Map<string, ReadingPosition>>;
  editButton: RefObject<HTMLButtonElement | null>;
  historyButton: RefObject<HTMLButtonElement | null>;
  id: string; setEditing: (editing: boolean) => void; onDirtyChange: (dirty: boolean) => void;
  forceRefresh: boolean;
}) {
  const [doc, setDoc] = useState<DocumentRecord | undefined>(() => (forceRefresh ? undefined : cachedDocFor(clientRef.current, id)));
  const [reloadCount, setReloadCount] = useState(0);
  const [error, setError] = useState<{ message: string; conflict?: boolean } | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const cancel = useInlineConfirmation<true>(saving);
  const [preview, setPreview] = useState(false);
  const [history, showHistory] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const selected = useRef<HTMLElement | null>(null);
  const selection = useRef<{ start: number; end: number; top?: number }>({ start: 0, end: 0 });
  const reader = useRef<HTMLDivElement>(null);
  const editor = useRef<HTMLTextAreaElement>(null);
  const [sections, setSections] = useState<HTMLElement[]>([]);
  const [current, setCurrent] = useState<HTMLElement>();
  function activeHeading() {
    const port = reader.current;
    if (!port) return;
    const top = port.getBoundingClientRect().top;
    if (port.scrollTop + port.clientHeight >= port.scrollHeight - 1) {
      // Several short final sections can share the same clamped jump position.
      const target = selected.current;
      if (target && target.getBoundingClientRect().top >= top) return target;
      if (port.scrollTop > 0) return sections.at(-1);
    }
    const edge = top + 32;
    let low = 0;
    let high = sections.length;
    while (low < high) {
      const mid = Math.floor((low + high) / 2);
      if (sections[mid].getBoundingClientRect().top <= edge) low = mid + 1;
      else high = mid;
    }
    return sections[low - 1];
  }
  useLayoutEffect(() => { setCurrent(activeHeading()); }, [sections, collapsed]);
  function remember(target?: HTMLElement | null) {
    const port = reader.current;
    // Restoring scroll can fire before the remounted Markdown reports its headings.
    if (!port || sections[0]?.isConnected === false) return;
    const heading = target ?? activeHeading();
    if (selected.current !== heading) selected.current = null;
    setCurrent(heading);
    if (preview) return;
    positions.current.set(id, {
      top: port.scrollTop, heading: heading?.dataset.source,
      delta: heading && heading.getBoundingClientRect().top - port.getBoundingClientRect().top,
    });
  }
  const readerReady = useCallback((headings: HTMLElement[]) => {
    setSections(headings);
    const port = reader.current;
    if (!port) return;
    if (preview) {
      selected.current = [...headings].reverse().find(node => Number(node.dataset.source) <= selection.current.start) ?? null;
      selected.current?.scrollIntoView?.({ block: "start" });
      return;
    }
    const saved = positions.current.get(id);
    if (saved) {
      const heading = headings.find(node => node.dataset.source === saved.heading);
      selected.current = heading ?? null;
      port.scrollTop = heading && saved.delta != null
        ? port.scrollTop + heading.getBoundingClientRect().top - port.getBoundingClientRect().top - saved.delta
        : saved.top;
      return;
    }
    if (!searchTerm || initialId !== id) return;
    const term = searchTerm.toLowerCase();
    const block = Array.from(port.querySelectorAll<HTMLElement>("h1,h2,h3,h4,p,li,td,th,pre"))
      .find(node => node.textContent?.toLowerCase().includes(term));
    if (block) {
      block.tabIndex = -1;
      block.focus({ preventScroll: true });
      block.scrollIntoView?.({ block: "center", inline: "nearest" });
    }
  }, [id, initialId, searchTerm, positions, preview]);
  const client = clientRef.current;
  useEffect(() => {
    if (!client) {
      setError({ message: "Documents are unavailable without a Hub connection." });
      return;
    }
    setError(null);
    const controller = new AbortController();
    const { signal } = controller;
    void client.getDocument(id, signal).then(next => {
      if (!signal.aborted && next.id === id) {
        storeCachedDoc(client, next);
        setDoc(next);
      }
    }).catch(err => {
      if (!signal.aborted) setError({ message: err instanceof HubApiError && err.status === 404
        ? "This document is unavailable on this Hub or the Space no longer exists." : describeHubError(err, "Could not load document.") });
    });
    return () => controller.abort();
  }, [client, id, reloadCount]);
  const edit = (value: string | null) => {
    if (value !== null) {
      const bounds = reader.current?.getBoundingClientRect();
      const target = selected.current?.getBoundingClientRect();
      const heading = target && bounds && target.bottom >= bounds.top && target.top <= bounds.bottom
        ? selected.current : activeHeading();
      remember(heading);
      const start = heading && !history ? Number(heading.dataset.source) : 0;
      selection.current = { start, end: start };
    }
    selected.current = null;
    setDraft(value);
    cancel.close();
    setEditing(value !== null);
    setPreview(false);
    showHistory(false);
    setError(null);
  };
  const togglePreview = () => {
    if (editor.current) {
      const { selectionStart, selectionEnd, scrollTop } = editor.current;
      selection.current = { start: selectionStart, end: selectionEnd, top: scrollTop };
    }
    setPreview(value => !value);
  };
  const draftEditing = draft !== null;
  useLayoutEffect(() => {
    const field = editor.current;
    if (field) {
      const { start, end, top } = selection.current;
      // Focusing reveals the existing caret, not a range set afterwards.
      field.setSelectionRange(start, end);
      field.focus();
      if (top !== undefined) field.scrollTop = top;
    }
    if (reader.current && !preview) {
      reader.current.scrollTop = positions.current.get(id)?.top ?? 0;
    }
  }, [draftEditing, preview, history, id, positions, doc]);
  useLayoutEffect(() => {
    // A removed view or temporarily disabled save control can leave focus on body.
    if (document.activeElement !== document.body) return;
    const target = history ? historyButton.current : editor.current ?? reader.current;
    target?.focus({ preventScroll: true });
  }, [draftEditing, preview, history, historyButton, doc, error]);
  const dirty = draft !== null && draft !== doc?.markdown;
  useEffect(() => onDirtyChange(dirty), [dirty, onDirtyChange]);
  const bytes = new TextEncoder().encode(draft ?? doc?.markdown ?? "").length;
  const save = async () => {
    if (!canManage || !client || !doc || draft === null || !dirty || saving || bytes > 65536) return;
    setError(null);
    setSaving(true);
    try {
      const saved = await client.putDocument(id, { markdown: draft, expectedRevision: doc.revision });
      storeCachedDoc(client, saved);
      setDoc(saved);
      edit(null);
    } catch (err) {
      if (err instanceof HubApiError && err.status === 409) {
        setError({ conflict: true, message: `Revision conflict${err.revision != null ? ` · Hub rev ${err.revision}` : ""}. Review the diff or copy your draft before reloading.` });
      } else {
        setError({ message: describeHubError(err, "Could not save document.") });
      }
    } finally { setSaving(false); }
  };
  const author = doc?.updatedBy;
  const worker = author?.kind === "worker" && workers.find(w => w.workerId === author.workerId);
  const byline = author?.kind === "admin" ? "Admin" : author && (worker ? workerLabel(worker) : `Worker ${author.workerId}`);
  const markdown = (draft ?? doc?.markdown)?.replace(/\r\n/g, "\n");
  // Pre-reserve the outline rail from raw Markdown headings so the reader doesn't shift sideways after Markdown mounts.
  const rail = sections.length >= 3 || (markdown?.match(/^ {0,3}#{1,4}[ \t]+\S/gm)?.length ?? 0) >= 3;
  const draftStatus = saving ? "Saving…" : draftEditing && !canManage ? "Read only" : dirty ? "Unsaved changes" : null;
  return <>
    {error && <div role="status" className="hub-empty-hint">{error.message}
      {draft !== null && <div><Button size="sm" onClick={() => onCopyText("draft", draft)}>Copy draft</Button>
        <Button size="sm" onClick={() => { if (client) docSessionCache.get(client)?.delete(id); edit(null); setDoc(undefined); setReloadCount(c => c + 1); }}>Discard &amp; reload</Button></div>}
      {error.conflict && client && draft !== null && <ConflictDiff client={client} id={id} draft={draft} />}
    </div>}
    {!doc ? !error && <EmptyState>Loading document…</EmptyState> : <>
      <div className="drawer-tools docs-meta">
        <div className="docs-info">
          <strong title={id}>Revision {doc.revision}</strong>
          {doc.updatedAtMs != null && <time title={formatTimestamp(doc.updatedAtMs)}> · {formatCompactDateTime(doc.updatedAtMs)}</time>}
          {draftStatus ? <span className="docs-draft" role="status">{draftStatus}</span> :
            byline && <span className="truncate" title={byline}>Updated by {byline}</span>}
        </div>
        {!history && (!draftEditing || preview) && markdown && sections.length > 0 && <>
          {rail && <IconButton className="docs-rail-toggle" label="Toggle document outline" aria-expanded={!collapsed}
            onClick={() => setCollapsed(!collapsed)}><PanelLeft size={16} /></IconButton>}
          <div className={rail ? "docs-menu" : undefined}><ResultSections headings={sections} documentReader={reader} /></div>
        </>}
        {draft === null ? <>
          <Button size="sm" variant="ghost" ref={historyButton} aria-label="Revisions" title="History (H)" aria-pressed={history} onClick={() => { selected.current = null; showHistory(!history); }}><History size={13} /><span>Revisions</span></Button>
          {!canManage ? <span>Read only</span> : !history && <Button size="sm" ref={editButton} title="Edit (E)" onClick={() => edit(doc.markdown)}>Edit</Button>}
        </> : <Button size="sm" onClick={togglePreview}>{preview ? "Write" : "Preview"}</Button>}
      </div>
      {history && client ? (
        <DocumentHistory client={client} doc={doc} onRestore={canManage ? edit : undefined} />
      ) : draft !== null && !preview ? (
        <textarea ref={editor} className="docs-editor mono" aria-label={`Edit ${id}`} readOnly={saving || !canManage}
          value={draft} onChange={e => setDraft(e.target.value)}
          onKeyDown={e => {
            if (!e.nativeEvent.isComposing && !e.defaultPrevented && (e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
              e.preventDefault();
              if (!cancel.value && !e.repeat) void save();
            }
          }}
          placeholder="Write Markdown…" />
      ) : (
        <div className="docs-stage">
          {rail && !collapsed && markdown && <nav className="docs-rail" aria-label="On this page">
            <strong>On this page</strong>
            {sections.map(heading => <button key={heading.dataset.source} type="button" data-level={heading.tagName}
              aria-current={current === heading ? "location" : undefined}
              onClick={() => {
                heading.focus({ preventScroll: true });
                heading.scrollIntoView({ block: "start" });
              }}>{heading.textContent}</button>)}
          </nav>}
          <div ref={reader} className="docs-reader" role="region" aria-label={`${id} content`} tabIndex={0}
            onScroll={() => remember()} onFocus={event => {
              selected.current = event.target.matches("[data-source]") ? event.target : null;
              if (selected.current) setCurrent(selected.current);
            }} onClick={event => { selected.current = (event.target as HTMLElement).closest("[data-source]"); }}>
            {markdown ? <MarkdownText documentMode markdown={markdown} onCopyText={onCopyText} onSections={readerReady} /> : <p className="text-muted">No content yet.</p>}
          </div>
        </div>
      )}
      {draft !== null && <div className="drawer-tools docs-footer" onKeyDown={cancel.value ? cancel.onKeyDown : undefined}>
        <span data-over={bytes > 65536 || undefined}>{bytes.toLocaleString()} / 65,536 bytes</span>
        {cancel.value ? (
          <>
            <span className="docs-draft" role="status">Discard unsaved changes?</span>
            <Button ref={cancel.cancelRef} size="sm" onClick={cancel.cancel}>Keep editing</Button>
            <Button size="sm" variant="danger" onClick={() => edit(null)}>Discard</Button>
          </>
        ) : (
          <>
            <Button size="sm" disabled={saving} onClick={() => { if (dirty) cancel.open(true, editor.current ?? reader.current); else edit(null); }}>Cancel</Button>
            <Button variant="primary" size="sm" disabled={!canManage || saving || bytes > 65536 || !dirty} aria-busy={saving} onClick={save}>Save rev {doc.revision + 1}</Button>
          </>
        )}
      </div>}
    </>}
  </>;
}
