/**
 * Coordinator Documents & Space Board modal.
 *
 * Manages the three fixed coordinator-only Markdown slots (`hub:memory`,
 * `space:<id>:board`, `space:<id>:memory`) with optimistic locking
 * (`expectedRevision` / 409 Conflict) and up to 5 retained prior revisions.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { AlertTriangle, BookOpen, Copy, FileText, History, Pencil, RefreshCw, X } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { DocumentAuthor, DocumentRecord, DocumentRevision, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError, isAbortError } from "../../api/http";
import { formatCompactDateTime } from "../../format";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { ALL_TASKS } from "../../model/taskSpaces";
import { workerLabel } from "../../model/workerPresence";
import { Dialog } from "../../shared/ui/Dialog";
import { MarkdownText } from "../taskDetail/MarkdownText";

const MAX_DOC_BYTES = 65_536;

export interface DocumentsModalProps {
  readonly clientRef: RefObject<HubClient | null>;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly currentSpace: string | null;
  readonly workers: readonly WorkerRecord[];
  readonly canManage: boolean;
  readonly returnFocusRef?: RefObject<HTMLButtonElement | null>;
  readonly onClose: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

interface DocSlot {
  readonly id: string;
  readonly label: string;
  readonly kind: "hub-memory" | "space-board" | "space-memory";
  readonly spaceName?: string;
}

function utf8ByteLength(text: string): number {
  return new TextEncoder().encode(text).length;
}

function formatAuthor(author: DocumentAuthor | null, workerById: ReadonlyMap<string, WorkerRecord>): string {
  if (!author) return "Uninitialized";
  if (author.kind === "admin") return "Admin";
  const worker = workerById.get(author.workerId);
  return worker ? workerLabel(worker) : `Worker ${author.workerId.slice(-5)}`;
}

export function DocumentsModal({
  clientRef,
  spaces,
  currentSpace,
  workers,
  canManage,
  returnFocusRef,
  onClose,
  onCopyText,
}: DocumentsModalProps) {
  const defaultDocId = useMemo(() => {
    if (currentSpace && currentSpace !== ALL_TASKS && spaces.some((s) => s.id === currentSpace)) {
      return `space:${currentSpace}:board`;
    }
    return "hub:memory";
  }, [currentSpace, spaces]);

  const [selectedId, setSelectedId] = useState<string>(defaultDocId);
  const [doc, setDoc] = useState<DocumentRecord | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [editing, setEditing] = useState(false);
  const [draftMarkdown, setDraftMarkdown] = useState("");
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [conflictRevision, setConflictRevision] = useState<number | null>(null);

  const [historyOpen, setHistoryOpen] = useState(false);
  const [revisions, setRevisions] = useState<DocumentRevision[]>([]);
  const [revisionsLoading, setRevisionsLoading] = useState(false);
  const [selectedRevision, setSelectedRevision] = useState<DocumentRevision | null>(null);

  const closeRef = useRef<HTMLButtonElement | null>(null);

  const workerById = useMemo(
    () => new Map(workers.map((w) => [w.workerId, w] as const)),
    [workers],
  );

  const slots = useMemo<DocSlot[]>(() => {
    const list: DocSlot[] = [
      { id: "hub:memory", label: "Hub Memory", kind: "hub-memory" },
    ];
    for (const space of spaces) {
      list.push({
        id: `space:${space.id}:board`,
        label: "Board",
        kind: "space-board",
        spaceName: space.name,
      });
      list.push({
        id: `space:${space.id}:memory`,
        label: "Memory",
        kind: "space-memory",
        spaceName: space.name,
      });
    }
    return list;
  }, [spaces]);

  const loadDocument = useCallback(async (id: string, signal?: AbortSignal) => {
    const client = clientRef.current;
    if (!client) {
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    setSaveError(null);
    setConflictRevision(null);
    try {
      const next = await client.getDocument(id, signal);
      if (signal?.aborted) return;
      setDoc(next);
    } catch (err: unknown) {
      if (isAbortError(err)) return;
      setDoc(null);
      setError(describeHubError(err, "Failed to load document."));
    } finally {
      if (!signal?.aborted) setLoading(false);
    }
  }, [clientRef]);

  const loadRevisions = useCallback(async (id: string, signal?: AbortSignal) => {
    const client = clientRef.current;
    if (!client) return;
    setRevisionsLoading(true);
    try {
      const res = await client.listDocumentRevisions(id, undefined, signal);
      if (signal?.aborted) return;
      setRevisions(res.revisions);
      setSelectedRevision((prev) =>
        prev && res.revisions.some((r) => r.revision === prev.revision) ? prev : res.revisions[0] ?? null,
      );
    } catch (err: unknown) {
      if (isAbortError(err)) return;
      setRevisions([]);
    } finally {
      if (!signal?.aborted) setRevisionsLoading(false);
    }
  }, [clientRef]);

  useEffect(() => {
    const controller = new AbortController();
    setEditing(false);
    setHistoryOpen(false);
    setSelectedRevision(null);
    void loadDocument(selectedId, controller.signal);
    return () => controller.abort();
  }, [selectedId, loadDocument]);

  useEffect(() => {
    if (!historyOpen) return;
    const controller = new AbortController();
    void loadRevisions(selectedId, controller.signal);
    return () => controller.abort();
  }, [historyOpen, selectedId, loadRevisions]);

  const startEdit = (initialMarkdown?: string) => {
    setDraftMarkdown(initialMarkdown ?? doc?.markdown ?? "");
    setSaveError(null);
    setConflictRevision(null);
    setHistoryOpen(false);
    setEditing(true);
  };

  const handleSave = async () => {
    const client = clientRef.current;
    if (!client || !doc) return;
    const bytes = utf8ByteLength(draftMarkdown);
    if (bytes > MAX_DOC_BYTES) {
      setSaveError(`Document exceeds the 64 KiB limit (${bytes.toLocaleString()} bytes).`);
      return;
    }
    setSaving(true);
    setSaveError(null);
    setConflictRevision(null);
    try {
      const saved = await client.putDocument(selectedId, {
        markdown: draftMarkdown,
        expectedRevision: doc.revision,
      });
      setDoc(saved);
      setEditing(false);
    } catch (err: unknown) {
      if (err instanceof HubApiError && err.status === 409) {
        setConflictRevision(err.revision ?? doc.revision + 1);
        setSaveError(
          `Revision conflict: this document was updated to rev ${err.revision ?? "newer"} since you started editing.`,
        );
      } else {
        setSaveError(describeHubError(err, "Failed to save document."));
      }
    } finally {
      setSaving(false);
    }
  };

  const draftBytes = editing ? utf8ByteLength(draftMarkdown) : utf8ByteLength(doc?.markdown ?? "");
  const selectedSlot = slots.find((s) => s.id === selectedId);

  return (
    <Dialog
      onClose={onClose}
      className="prompts-modal docs-modal"
      label="Coordinator Documents and Space Board"
      initialFocus={closeRef}
      returnFocus={returnFocusRef}
    >
      <header className="prompts-modal-header">
        <div className="prompts-modal-heading">
          <BookOpen size={16} strokeWidth={1.8} aria-hidden="true" />
          <div className="prompts-modal-title-group">
            <h2 className="prompts-modal-title">Board &amp; Memory</h2>
            <p className="prompts-modal-sub">
              Coordinator-only Markdown slots with optimistic locking and 5-revision history. Never injected into Task Context.
            </p>
          </div>
        </div>
        <div className="prompts-modal-header-actions">
          <button
            type="button"
            className="icon-button"
            aria-label="Refresh document"
            title="Refresh"
            onClick={() => void loadDocument(selectedId)}
            disabled={loading}
          >
            <RefreshCw size={15} className={loading ? "spin" : undefined} aria-hidden="true" />
          </button>
          <button
            ref={closeRef}
            type="button"
            className="icon-button"
            aria-label="Close Board and Memory"
            onClick={onClose}
          >
            <X size={16} aria-hidden="true" />
          </button>
        </div>
      </header>

      <div className="prompts-modal-body">
        <aside className="prompts-scope-rail docs-rail" aria-label="Document slots">
          <div className="docs-rail-group">
            <div className="docs-rail-heading">Hub</div>
            <button
              type="button"
              className="docs-slot-btn"
              data-active={selectedId === "hub:memory" || undefined}
              onClick={() => setSelectedId("hub:memory")}
            >
              <FileText size={13} aria-hidden="true" />
              <span>Hub Memory</span>
              <code className="mono docs-slot-id">hub:memory</code>
            </button>
          </div>

          {spaces.map((space) => (
            <div key={space.id} className="docs-rail-group">
              <div className="docs-rail-heading">{space.name}</div>
              <button
                type="button"
                className="docs-slot-btn"
                data-active={selectedId === `space:${space.id}:board` || undefined}
                onClick={() => setSelectedId(`space:${space.id}:board`)}
              >
                <BookOpen size={13} aria-hidden="true" />
                <span>Space Board</span>
              </button>
              <button
                type="button"
                className="docs-slot-btn"
                data-active={selectedId === `space:${space.id}:memory` || undefined}
                onClick={() => setSelectedId(`space:${space.id}:memory`)}
              >
                <FileText size={13} aria-hidden="true" />
                <span>Space Memory</span>
              </button>
            </div>
          ))}
        </aside>

        <section className="prompts-preview-pane docs-pane">
          <div className="docs-pane-bar">
            <div className="docs-pane-meta">
              <strong className="docs-pane-title">
                {selectedSlot?.spaceName ? `${selectedSlot.spaceName} · ${selectedSlot.label}` : "Hub Memory"}
              </strong>
              <code className="hub-pill mono">{selectedId}</code>
              {doc && (
                <span className="hub-pill hub-pill-accent tabular">rev {doc.revision}</span>
              )}
              {doc && doc.revision > 0 && (
                <span className="docs-author-meta">
                  {formatAuthor(doc.updatedBy, workerById)}
                  {doc.updatedAtMs ? ` · ${formatCompactDateTime(doc.updatedAtMs)}` : ""}
                </span>
              )}
            </div>
            <div className="docs-pane-actions">
              {!editing && doc && doc.markdown && (
                <button
                  type="button"
                  className="button button-sm button-ghost"
                  onClick={() => onCopyText(selectedId, doc.markdown)}
                >
                  <Copy size={13} aria-hidden="true" />
                  <span>Copy</span>
                </button>
              )}
              {!editing && doc && doc.revision > 1 && (
                <button
                  type="button"
                  className="button button-sm"
                  data-active={historyOpen || undefined}
                  aria-pressed={historyOpen}
                  onClick={() => setHistoryOpen((v) => !v)}
                >
                  <History size={13} aria-hidden="true" />
                  <span>Revisions</span>
                </button>
              )}
              {canManage && !editing && doc && (
                <button
                  type="button"
                  className="button button-sm button-primary"
                  onClick={() => startEdit()}
                >
                  <Pencil size={13} aria-hidden="true" />
                  <span>{doc.revision === 0 ? "Initialize" : "Edit"}</span>
                </button>
              )}
            </div>
          </div>

          {error && (
            <div className="alert alert-error hub-surface-alert" role="alert">
              <span>{error}</span>
              <button type="button" className="button button-sm" onClick={() => void loadDocument(selectedId)}>
                Retry
              </button>
            </div>
          )}

          {saveError && (
            <div className="alert alert-error hub-surface-alert" role="alert">
              <AlertTriangle size={14} aria-hidden="true" />
              <span>{saveError}</span>
              {conflictRevision !== null && (
                <button
                  type="button"
                  className="button button-sm"
                  onClick={() => {
                    onCopyText("unsaved draft", draftMarkdown);
                    setEditing(false);
                    void loadDocument(selectedId);
                  }}
                >
                  Copy draft &amp; reload rev {conflictRevision}
                </button>
              )}
            </div>
          )}

          {loading ? (
            <p className="hub-empty-hint">Loading {selectedId}…</p>
          ) : editing ? (
            <div className="docs-editor">
              <textarea
                className="docs-textarea mono"
                value={draftMarkdown}
                onChange={(e) => setDraftMarkdown(e.target.value)}
                placeholder={`Write Markdown for ${selectedId}…`}
                aria-label={`Edit ${selectedId}`}
                spellCheck={false}
              />
              <div className="docs-editor-footer">
                <span className="tabular text-muted" data-over={draftBytes > MAX_DOC_BYTES || undefined}>
                  {draftBytes.toLocaleString()} / {MAX_DOC_BYTES.toLocaleString()} bytes · expectedRevision {doc?.revision ?? 0}
                </span>
                <div className="docs-editor-buttons">
                  <button
                    type="button"
                    className="button button-sm button-ghost"
                    onClick={() => {
                      setEditing(false);
                      setSaveError(null);
                      setConflictRevision(null);
                    }}
                    disabled={saving}
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    className="button button-sm button-primary"
                    onClick={() => void handleSave()}
                    disabled={saving || draftBytes > MAX_DOC_BYTES}
                  >
                    {saving ? "Saving…" : `Save rev ${(doc?.revision ?? 0) + 1}`}
                  </button>
                </div>
              </div>
            </div>
          ) : historyOpen ? (
            <div className="docs-revisions-split">
              <div className="docs-revisions-list">
                <div className="docs-revisions-head">Retained prior revisions (max 5)</div>
                {revisionsLoading ? (
                  <p className="hub-empty-hint">Loading revisions…</p>
                ) : revisions.length === 0 ? (
                  <p className="hub-empty-hint">No prior revisions retained yet.</p>
                ) : (
                  revisions.map((rev) => (
                    <button
                      key={rev.revision}
                      type="button"
                      className="docs-rev-item"
                      data-active={selectedRevision?.revision === rev.revision || undefined}
                      onClick={() => setSelectedRevision(rev)}
                    >
                      <span className="mono">rev {rev.revision}</span>
                      <span className="docs-rev-meta">
                        {formatAuthor(rev.updatedBy, workerById)} · {formatCompactDateTime(rev.savedAtMs)}
                      </span>
                    </button>
                  ))
                )}
              </div>
              <div className="docs-revisions-preview">
                {selectedRevision ? (
                  <>
                    <div className="docs-revisions-preview-bar">
                      <span className="mono">Revision {selectedRevision.revision}</span>
                      <div className="docs-pane-actions">
                        <button
                          type="button"
                          className="button button-sm button-ghost"
                          onClick={() => onCopyText(`${selectedId}@rev${selectedRevision.revision}`, selectedRevision.markdown)}
                        >
                          Copy
                        </button>
                        {canManage && (
                          <button
                            type="button"
                            className="button button-sm"
                            onClick={() => startEdit(selectedRevision.markdown)}
                          >
                            Restore into editor
                          </button>
                        )}
                      </div>
                    </div>
                    <div className="docs-markdown-view">
                      <MarkdownText markdown={selectedRevision.markdown || "*Empty revision*"} />
                    </div>
                  </>
                ) : (
                  <p className="hub-empty-hint">Select a revision to inspect.</p>
                )}
              </div>
            </div>
          ) : doc && doc.markdown.trim() ? (
            <div className="docs-markdown-view">
              <MarkdownText markdown={doc.markdown} />
            </div>
          ) : (
            <div className="docs-empty-state">
              <p>This slot is uninitialized (<code>rev 0</code>).</p>
              {canManage && (
                <button type="button" className="button button-sm button-primary" onClick={() => startEdit("")}>
                  Initialize {selectedId}
                </button>
              )}
            </div>
          )}
        </section>
      </div>
    </Dialog>
  );
}
