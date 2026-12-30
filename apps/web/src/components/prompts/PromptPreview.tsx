import { useEffect, useRef, useState } from "react";
import { Copy, Pencil, Trash2 } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { PromptRecord, PromptSummary } from "../../api/types";
import { formatRelativeTime } from "../../format";
import { Button } from "../../shared/ui/Button";
import { useInlineConfirmation } from "../../shared/ui/useInlineConfirmation";
import { EffectivePrompt, PromptMarkdown } from "./EffectivePrompt";
import { formatBytes, PROMPT_MAX_BYTES, PromptEditor } from "./PromptEditor";
import { SCOPE_ICONS, type PromptSelection } from "./PromptScopeTree";

interface PromptPreviewProps {
  client: HubClient | null;
  revision: string;
  selection: PromptSelection;
  summary?: PromptSummary;
  record: PromptRecord | null;
  loading: boolean;
  error: string | null;
  saving: boolean;
  canManage: boolean;
  unsavedDraft?: string;
  onDraftChange: (text: string | null) => void;
  onCopyText: (label: string, text: string) => void;
  actionError: string | null;
  dismissError: () => void;
  onWrite: (text: string | null) => Promise<boolean>;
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

/** Keyed by scope: confirmations, focus and write errors never move to another record. */
export function PromptPreview({
  client, revision, selection, summary, record, loading, error, saving, canManage, unsavedDraft,
  onDraftChange, onCopyText, onWrite, actionError, dismissError,
}: PromptPreviewProps) {
  // Freeze the clean editor at entry: a refresh can fail or replace the preview while typing.
  const [editBase, setEditBase] = useState<string | null>(null);
  const [effectiveOpen, setEffectiveOpen] = useState(false);
  const deletion = useInlineConfirmation<true>(saving);
  const confirmDelete = deletion.value !== null;
  const editTrigger = useRef<HTMLButtonElement>(null);
  const restoreTrigger = useRef(false);
  const editing = canManage && (editBase !== null || unsavedDraft !== undefined);
  const draft = unsavedDraft ?? editBase ?? "";
  const supportsEffective = selection.kind === "space" || selection.kind === "worker";
  const Icon = SCOPE_ICONS[selection.kind];
  const pendingTitle = "Wait for the pending write to finish";

  useEffect(() => {
    if (!editing && restoreTrigger.current) {
      restoreTrigger.current = false;
      editTrigger.current?.focus({ preventScroll: true });
    }
  }, [editing]);

  function beginEdit() {
    dismissError();
    setEditBase(record?.text ?? "");
  }

  function cancelEdit() {
    restoreTrigger.current = true;
    setEditBase(null);
    onDraftChange(null);
    dismissError();
  }

  async function submit(text: string | null) {
    if (saving || !canManage || !await onWrite(text)) return;
    setEditBase(null);
    deletion.close();
  }

  return (
    <main className="prompts-preview" aria-label="Prompt preview">
      <div className="prompts-preview-head">
        <div className="prompts-preview-identity">
          <span className="prompts-preview-kicker">
            {selection.kind === "hub"
              ? "Hub Prompt · Global"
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
        {!editing && (record || supportsEffective) ? (
          <div
            className="prompts-preview-tools"
            style={confirmDelete ? { display: "none" } : undefined}
          >
            {supportsEffective && (
              <button
                type="button"
                className="prompts-copy-btn"
                aria-pressed={effectiveOpen}
                onClick={() => setEffectiveOpen(open => !open)}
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
                    dismissError();
                    deletion.open(true, event.currentTarget);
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

      {editing && error && <p className="prompts-empty prompts-error" role="alert">{error}</p>}
      {actionError !== null ? (
        <div className="prompts-action-error alert alert-error" role="alert">
          <span>{actionError}</span>
        </div>
      ) : null}

      {editing ? (
        <PromptEditor
          draft={draft}
          dirty={unsavedDraft !== undefined}
          saving={saving}
          scope={scopePhrase(selection)}
          onChange={text => {
            const clean = !loading && !error && text === (record?.text ?? "");
            if (clean) setEditBase(text);
            onDraftChange(clean ? null : text);
          }}
          onSave={() => void submit(draft)}
          onCancel={cancelEdit}
        />
      ) : confirmDelete ? (
        <div
          className="prompts-confirm"
          role="alertdialog"
          aria-label="Confirm Prompt deletion"
          onKeyDown={deletion.onKeyDown}
        >
          <p className="prompts-confirm-text">
            Delete the Prompt for {scopePhrase(selection)}? This cannot be undone.
          </p>
          <div className="prompts-confirm-actions">
            <Button
              ref={deletion.cancelRef}
              size="sm"
              onClick={deletion.cancel}
              disabled={saving}
            >
              Cancel
            </Button>
            <Button
              size="sm" variant="danger"
              onClick={() => void submit(null)}
              aria-busy={saving ? "true" : undefined}
              disabled={saving}
            >
              {saving ? "Deleting…" : "Delete"}
            </Button>
          </div>
        </div>
      ) : (
        <div className="prompts-preview-content">
          {effectiveOpen ? (
            <EffectivePrompt client={client} revision={revision} selection={selection}
              record={record} loading={loading} error={error} />
          ) : error !== null ? (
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
            <PromptMarkdown text={record.text} />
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
