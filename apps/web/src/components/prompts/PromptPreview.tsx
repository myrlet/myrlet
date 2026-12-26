/**
 * Right pane of the Prompts modal.
 *
 * Selecting a scope previews its one Markdown Prompt (rendered read-only) or
 * states plainly that the scope is unset. Management is inline: edit or create
 * with a textarea, save with one `PUT`, or delete with a confirmation. The
 * UTF-8 byte size and the 64 KiB limit sit next to the editor, and a Hub error
 * is surfaced inline instead of being swallowed.
 */

import { Button } from "../../shared/ui/Button";
import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import { Copy, FileText, Folder, Globe, Pencil, Server, Trash2 } from "lucide-react";

import type { PromptRecord, PromptSummary } from "../../api/types";
import { formatRelativeTime } from "../../format";
import type { PromptSelection } from "./PromptScopeTree";
import { useInlineConfirmation } from "../../shared/ui/useInlineConfirmation";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

/** Hard upper bound the Hub enforces on one Prompt's UTF-8 byte length. */
const PROMPT_MAX_BYTES = 64 * 1024;

export interface PromptPreviewProps {
  readonly selection: PromptSelection | null;
  readonly summary: PromptSummary | null;
  readonly record: PromptRecord | null;
  readonly loading: boolean;
  readonly error: string | null;
  /**
   * True while a save or delete is in flight for the selected scope. Edit, Create,
   * and Delete stay disabled until it settles, so one scope never has two writes.
   */
  readonly saving: boolean;
  readonly canManage?: boolean;
  /** Inline error from the last save/delete attempt. */
  readonly actionError: string | null;
  /** In-memory unsaved draft for this scope, if any. */
  readonly unsavedDraft?: string;
  /** Report draft changes (`null` clears the in-memory draft). */
  readonly onDraftChange?: (text: string | null) => void;
  readonly effectiveOpen?: boolean;
  readonly effectiveLoading?: boolean;
  readonly effectiveParts?: readonly { label: string; promptName: string; text: string }[] | null;
  readonly onToggleEffective?: () => void;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onSave: (text: string) => Promise<boolean>;
  readonly onDelete: () => Promise<boolean>;
  readonly onDismissActionError: () => void;
}

const SCOPE_ICONS = {
  hub: Globe,
  space: Folder,
  worker: Server,
  named: FileText,
} as const;

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  return `${(kib / 1024).toFixed(1)} MiB`;
}

const encoder = new TextEncoder();

/** UTF-8 byte length, the unit the Hub enforces for the 64 KiB bound. */
function utf8ByteLength(text: string): number {
  return encoder.encode(text).length;
}

function scopePhrase(selection: PromptSelection): string {
  if (selection.kind === "hub") return "the Hub";
  if (selection.kind === "space") return `Space “${selection.label}”`;
  if (selection.kind === "named") return `Named Prompt “${selection.promptName}”`;
  return `Worker “${selection.label}”`;
}

/** UI-only help for an empty scope; never stored, snapshotted, or sent as instructions. */
function emptyScopeHint(selection: PromptSelection): string {
  if (selection.kind === "hub") return "Set shared Myrlet usage and delivery guidance here.";
  if (selection.kind === "space") return "Add project conventions here.";
  if (selection.kind === "named") return "Named Prompts are referenced explicitly by key, not injected automatically.";
  return "Describe this Worker’s tools and environment.";
}

/** A blank or whitespace-only Prompt is rejected by the Hub; mirror it locally. */
function validatePromptText(text: string): string | null {
  if (text.trim() === "") {
    return "A Prompt cannot be blank.";
  }
  const bytes = utf8ByteLength(text);
  if (bytes > PROMPT_MAX_BYTES) {
    return `The Prompt is ${formatBytes(bytes)}; the limit is ${formatBytes(PROMPT_MAX_BYTES)}.`;
  }
  return null;
}

export function PromptPreview(props: PromptPreviewProps) {
  const {
    selection,
    summary,
    record,
    loading,
    error,
    saving,
    canManage = true,
    actionError,
    unsavedDraft,
    onDraftChange,
    effectiveOpen = false,
    effectiveLoading = false,
    effectiveParts = null,
    onToggleEffective,
    onCopyText,
    onSave,
    onDelete,
    onDismissActionError,
  } = props;

  const [editing, setEditing] = useState(unsavedDraft !== undefined);
  const [draft, setDraft] = useState(unsavedDraft ?? "");
  const [confirmDiscardEdit, setConfirmDiscardEdit] = useState(false);
  const editorRef = useRef<HTMLTextAreaElement | null>(null);
  const editTrigger = useRef<HTMLButtonElement | null>(null);
  const restoreTrigger = useRef(false);
  const {
    value: pendingDelete,
    cancelRef: cancelDeleteRef,
    open: openDeleteConfirm,
    cancel: cancelDeleteConfirm,
    close: closeDeleteConfirm,
    onKeyDown: deleteConfirmKeyDown,
  } = useInlineConfirmation<true>(saving);
  const confirmDelete = pendingDelete !== null;

  useEffect(() => {
    closeDeleteConfirm();
    setConfirmDiscardEdit(false);
    if (unsavedDraft !== undefined) {
      setDraft(unsavedDraft);
      setEditing(true);
    } else {
      setEditing(false);
    }
    // Only re-initialize when switching scopes; live draft edits update `unsavedDraft`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selection?.id]);

  useEffect(() => {
    if (!editing && unsavedDraft === undefined) {
      setDraft(record?.text ?? "");
    }
  }, [record?.text, editing, unsavedDraft]);

  useEffect(() => {
    if (editing) {
      editorRef.current?.focus();
    } else if (restoreTrigger.current) {
      restoreTrigger.current = false;
      editTrigger.current?.focus({ preventScroll: true });
    }
  }, [editing]);

  const draftBytes = useMemo(() => utf8ByteLength(draft), [draft]);
  const localError = editing ? validatePromptText(draft) : null;

  if (selection === null) {
    return (
      <main className="prompts-preview" aria-label="Prompt preview">
        <div className="prompts-preview-empty">Select a scope to preview its Prompt.</div>
      </main>
    );
  }

  const Icon = SCOPE_ICONS[selection.kind];

  const pendingTitle = "Wait for the pending write to finish";

  const isDirty = editing && draft !== (record?.text ?? "");

  const beginEdit = (): void => {
    if (saving || !canManage) return;
    setDraft(unsavedDraft ?? record?.text ?? "");
    setConfirmDiscardEdit(false);
    onDismissActionError();
    closeDeleteConfirm();
    setEditing(true);
  };

  const cancelEdit = (): void => {
    restoreTrigger.current = true;
    setConfirmDiscardEdit(false);
    setEditing(false);
    setDraft(record?.text ?? "");
    onDraftChange?.(null);
    onDismissActionError();
  };

  const requestCancelEdit = (): void => {
    if (isDirty) {
      setConfirmDiscardEdit(true);
      return;
    }
    cancelEdit();
  };

  const handleDraftChange = (nextText: string): void => {
    setDraft(nextText);
    const savedText = record?.text ?? "";
    onDraftChange?.(nextText === savedText ? null : nextText);
  };

  const save = async (): Promise<void> => {
    if (localError !== null) return;
    const saved = await onSave(draft);
    if (saved) setEditing(false);
  };

  const confirmRemove = async (): Promise<void> => {
    const removed = await onDelete();
    if (removed) closeDeleteConfirm();
  };

  return (
    <main className="prompts-preview" aria-label="Prompt preview">
      <div className="prompts-preview-head">
        <div className="prompts-preview-identity">
          <span className="prompts-preview-kicker">
            {selection.kind === "hub"
              ? "Hub Prompt"
              : selection.kind === "space"
                ? "Space Prompt"
                : selection.kind === "named"
                  ? "Named Prompt"
                  : "Worker Prompt"}
          </span>
          <h3 className="prompts-preview-name mono">{selection.promptName}</h3>
          <div className="prompts-preview-meta-row">
            {summary?.isDefault ? (
              <span className="prompts-source-badge" data-source="default">
                Myrlet default
              </span>
            ) : selection.kind === "hub" && summary ? (
              <span className="prompts-source-badge" data-source="custom">
                Customized
              </span>
            ) : selection.kind === "named" && summary ? (
              <span className="prompts-source-badge">Explicit key</span>
            ) : null}
            {summary ? (
              <span className="prompts-preview-meta tabular">
                {formatBytes(summary.byteLength)} · Updated{" "}
                {formatRelativeTime(summary.updatedAtMs)}
              </span>
            ) : (
              <span className="prompts-preview-meta">Not set</span>
            )}
          </div>
        </div>
        {!editing && (record || onToggleEffective) ? (
          <div
            className="prompts-preview-tools"
            style={confirmDelete ? { display: "none" } : undefined}
          >
            {onToggleEffective && (
              <button
                type="button"
                className="prompts-copy-btn"
                aria-pressed={effectiveOpen}
                onClick={onToggleEffective}
                title="Preview combined Hub → Scope delivery order"
              >
                <span>{effectiveOpen ? "Single scope" : "Effective preview"}</span>
              </button>
            )}
            {record && (
              <button
                type="button"
                className="prompts-copy-btn"
                onClick={() => onCopyText(`Prompt ${selection.promptName}`, record.text)}
                title="Copy prompt text"
              >
                <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>Copy</span>
              </button>
            )}
            {record && canManage ? (
              <>
                <button
                  type="button"
                  ref={editTrigger}
                  className="prompts-copy-btn"
                  onClick={beginEdit}
                  disabled={saving}
                  title={saving ? pendingTitle : "Edit Prompt"}
                >
                  <Pencil size={12} strokeWidth={1.75} aria-hidden="true" />
                  <span>Edit</span>
                </button>
                <button
                  type="button"
                  className="prompts-copy-btn prompts-delete-btn"
                  onClick={(event) => {
                    if (saving) return;
                    onDismissActionError();
                    openDeleteConfirm(true, event.currentTarget);
                  }}
                  disabled={saving}
                  title={saving ? pendingTitle : "Delete Prompt"}
                >
                  <Trash2 size={12} strokeWidth={1.75} aria-hidden="true" />
                  <span>Delete</span>
                </button>
              </>
            ) : null}
          </div>
        ) : null}
      </div>

      {saving && !editing && !confirmDelete ? (
        <p className="prompts-pending-note" role="status">
          A write to this Prompt is still in progress.
        </p>
      ) : null}

      {actionError !== null ? (
        <div className="prompts-action-error alert alert-error" role="alert">
          <span>{actionError}</span>
        </div>
      ) : null}

      {editing ? (
        <div className="prompts-editor">
          <label className="prompts-editor-label" htmlFor="prompts-editor-text">
            Markdown
          </label>
          <textarea
            id="prompts-editor-text"
            ref={editorRef}
            className="prompts-editor-textarea"
            value={draft}
            readOnly={saving}
            spellCheck={false}
            aria-describedby="prompts-editor-size"
            onChange={(event) => handleDraftChange(event.target.value)}
            onKeyDown={(event) => {
              if ((event.metaKey || event.ctrlKey) && event.key === "Enter" && !saving && localError === null) {
                event.preventDefault();
                void save();
                return;
              }
              if (event.key === "Escape" && !saving) {
                event.preventDefault();
                event.stopPropagation();
                requestCancelEdit();
              }
            }}
          />
          {confirmDiscardEdit ? (
            <div className="prompts-confirm" role="alertdialog" aria-label="Discard unsaved Prompt draft">
              <p className="prompts-confirm-text">Discard unsaved edits to {scopePhrase(selection)}?</p>
              <div className="prompts-confirm-actions">
                <Button size="sm" onClick={() => setConfirmDiscardEdit(false)}>Keep editing</Button>
                <Button size="sm" variant="danger" onClick={cancelEdit}>Discard</Button>
              </div>
            </div>
          ) : null}
          <div className="prompts-editor-foot">
            <span
              id="prompts-editor-size"
              className="prompts-editor-size tabular"
              data-over={draftBytes > PROMPT_MAX_BYTES ? "true" : undefined}
            >
              {formatBytes(draftBytes)} / {formatBytes(PROMPT_MAX_BYTES)}
            </span>
            {localError !== null ? (
              <span className="prompts-editor-error" role="alert">
                {localError}
              </span>
            ) : null}
            <span className="header-spacer" />
            <Button
              size="sm"
              onClick={requestCancelEdit}
              disabled={saving}
            >
              Cancel
            </Button>
            <Button
              size="sm" variant="primary"
              onClick={() => void save()}
              aria-busy={saving ? "true" : undefined}
              disabled={saving || localError !== null}
            >
              {saving ? "Saving…" : "Save"}
            </Button>
          </div>
        </div>
      ) : confirmDelete ? (
        <div
          className="prompts-confirm"
          role="alertdialog"
          aria-label="Confirm Prompt deletion"
          onKeyDown={deleteConfirmKeyDown}
        >
          <p className="prompts-confirm-text">
            Delete the Prompt for {scopePhrase(selection)}? This cannot be undone.
          </p>
          <div className="prompts-confirm-actions">
            <Button
              ref={cancelDeleteRef}
              size="sm"
              onClick={cancelDeleteConfirm}
              disabled={saving}
            >
              Cancel
            </Button>
            <Button
              size="sm" variant="danger"
              onClick={() => void confirmRemove()}
              aria-busy={saving ? "true" : undefined}
              disabled={saving}
            >
              {saving ? "Deleting…" : "Delete"}
            </Button>
          </div>
        </div>
      ) : effectiveOpen ? (
        <div className="prompts-preview-content">
          {effectiveLoading ? (
            <p className="prompts-empty">Loading effective prompt chain…</p>
          ) : !effectiveParts || effectiveParts.length === 0 ? (
            <p className="prompts-empty">No configured prompts in this chain.</p>
          ) : (
            <div className="flex flex-col gap-5">
              {effectiveParts.map((part, idx) => (
                <section key={part.promptName} className="flex flex-col gap-2">
                  <header className="flex items-center justify-between gap-2 border-b border-[var(--border-subtle)] pb-1.5 text-[length:var(--type-meta)] text-[var(--text-muted)]">
                    <span className="font-medium text-[var(--text-secondary)]">
                      {idx + 1}. {part.label}
                    </span>
                    <span className="mono">{part.promptName}</span>
                  </header>
                  <Suspense fallback={<pre className="prompts-raw-text">{part.text}</pre>}>
                    <ResultMarkdown markdown={part.text} />
                  </Suspense>
                </section>
              ))}
            </div>
          )}
        </div>
      ) : (
        <div className="prompts-preview-content">
          {error !== null ? (
            <p className="prompts-empty prompts-error" role="alert">
              {error}
            </p>
          ) : loading ? (
            <p className="prompts-empty">Loading Prompt…</p>
          ) : record === null ? (
            <div className="prompts-scope-unset">
              <Icon size={20} strokeWidth={1.5} aria-hidden="true" />
              <h3>No Prompt set</h3>
              <p>
                {scopePhrase(selection)} is empty. {emptyScopeHint(selection)}
              </p>
              {canManage ? (
                <Button
                  size="sm"
                  ref={editTrigger}
                  onClick={beginEdit}
                  disabled={saving}
                  title={saving ? pendingTitle : undefined}
                >
                  <Pencil size={12} strokeWidth={1.75} aria-hidden="true" />
                  <span>Create Prompt</span>
                </Button>
              ) : null}
            </div>
          ) : (
            <Suspense fallback={<pre className="prompts-raw-text">{record.text}</pre>}>
              <ResultMarkdown markdown={record.text} />
            </Suspense>
          )}
        </div>
      )}

      {!editing && !confirmDelete ? (
        <p className="prompts-scope-note">
          {selection.kind === "hub"
            ? "Applies to every Task claim."
            : selection.kind === "space"
              ? "Applies to Tasks claimed in this Space."
              : selection.kind === "named"
                ? "Referenced explicitly by key; not injected automatically."
                : "Applies to Tasks claimed by this Worker."}{" "}
          Limit {formatBytes(PROMPT_MAX_BYTES)}.
        </p>
      ) : null}
    </main>
  );
}
