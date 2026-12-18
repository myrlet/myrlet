/**
 * Static Role (Task Blueprint) management modal.
 *
 * Roles are submit-time templates stored on the Hub (`GET/PUT/DELETE /v1/roles`).
 * Editing or deleting a Role only affects future submissions; existing Tasks
 * remain immutable snapshots.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { Check, Copy, Plus, RefreshCw, Shield, Trash2, X } from "lucide-react";

import type { HubClient } from "../../api/client";
import type {
  Capability,
  ExecutionCompletionPolicy,
  ExecutorKind,
  PromptSummary,
  PutRoleRequest,
  RoleRecord,
  WorkerRecord,
} from "../../api/types";
import { describeHubError } from "../../api/errors";
import { isAbortError } from "../../api/http";
import { formatCompactDateTime } from "../../format";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { Dialog } from "../../shared/ui/Dialog";

export interface RolesModalProps {
  readonly clientRef: RefObject<HubClient | null>;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly capabilities: readonly Capability[];
  readonly canManage: boolean;
  readonly returnFocusRef?: RefObject<HTMLButtonElement | null>;
  readonly onClose: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

interface RoleDraft {
  name: string;
  description: string;
  promptKey: string;
  spaceId: string;
  tagsText: string;
  requiredCapabilities: string[];
  preferredExecutorKind: ExecutorKind | "";
  preferredWorkerId: string;
  preferredModel: string;
  completionPolicy: ExecutionCompletionPolicy | "";
  timeoutSeconds: string;
}

const EMPTY_DRAFT: RoleDraft = {
  name: "",
  description: "",
  promptKey: "",
  spaceId: "",
  tagsText: "",
  requiredCapabilities: [],
  preferredExecutorKind: "",
  preferredWorkerId: "",
  preferredModel: "",
  completionPolicy: "",
  timeoutSeconds: "",
};

const SLUG_RE = /^[a-z0-9](?:[a-z0-9-]{0,57}[a-z0-9])?$/;

function draftFromRole(role: RoleRecord): RoleDraft {
  return {
    name: role.name,
    description: role.description,
    promptKey: role.promptKey ?? "",
    spaceId: role.spaceId ?? "",
    tagsText: role.tags.join(", "),
    requiredCapabilities: [...(role.routing.requiredCapabilities ?? [])],
    preferredExecutorKind: role.routing.preferredExecutorKind ?? "",
    preferredWorkerId: role.routing.preferredWorkerId ?? "",
    preferredModel: role.execution.preferredModel ?? "",
    completionPolicy: role.execution.completionPolicy ?? "",
    timeoutSeconds: role.execution.timeoutSeconds != null ? String(role.execution.timeoutSeconds) : "",
  };
}

function isNamedPrompt(summary: PromptSummary): boolean {
  return (
    summary.id !== "hub" &&
    !summary.id.startsWith("space:") &&
    !summary.id.startsWith("worker:")
  );
}

export function RolesModal({
  clientRef,
  spaces,
  workers,
  capabilities,
  canManage,
  returnFocusRef,
  onClose,
  onCopyText,
}: RolesModalProps) {
  const [roles, setRoles] = useState<RoleRecord[]>([]);
  const [namedPrompts, setNamedPrompts] = useState<PromptSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [selectedName, setSelectedName] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState<RoleDraft>(EMPTY_DRAFT);
  const [saving, setSaving] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [copiedCmd, setCopiedCmd] = useState(false);

  const closeRef = useRef<HTMLButtonElement | null>(null);

  const loadData = useCallback(async (signal?: AbortSignal) => {
    const client = clientRef.current;
    if (!client) {
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const [rolesRes, promptsRes] = await Promise.all([
        client.listRoles(signal),
        client.listPrompts(signal).catch(() => ({ prompts: [] })),
      ]);
      if (signal?.aborted) return;
      setRoles(rolesRes.roles);
      setNamedPrompts(promptsRes.prompts.filter(isNamedPrompt));
      setSelectedName((prev) => {
        if (prev && rolesRes.roles.some((r) => r.name === prev)) return prev;
        return rolesRes.roles[0]?.name ?? null;
      });
    } catch (err: unknown) {
      if (isAbortError(err)) return;
      setError(describeHubError(err, "Failed to load Roles."));
    } finally {
      if (!signal?.aborted) setLoading(false);
    }
  }, [clientRef]);

  useEffect(() => {
    const controller = new AbortController();
    void loadData(controller.signal);
    return () => controller.abort();
  }, [loadData]);

  const selectedRole = useMemo(
    () => (creating ? null : roles.find((r) => r.name === selectedName) ?? null),
    [creating, roles, selectedName],
  );

  const startCreate = () => {
    setCreating(true);
    setEditing(true);
    setConfirmDelete(false);
    setActionError(null);
    setDraft(EMPTY_DRAFT);
  };

  const startEdit = (role: RoleRecord) => {
    setCreating(false);
    setEditing(true);
    setConfirmDelete(false);
    setActionError(null);
    setDraft(draftFromRole(role));
  };

  const cancelEdit = () => {
    setCreating(false);
    setEditing(false);
    setActionError(null);
  };

  const selectRole = (name: string) => {
    setCreating(false);
    setEditing(false);
    setConfirmDelete(false);
    setActionError(null);
    setSelectedName(name);
  };

  const toggleCapability = (cap: string) => {
    setDraft((prev) => ({
      ...prev,
      requiredCapabilities: prev.requiredCapabilities.includes(cap)
        ? prev.requiredCapabilities.filter((c) => c !== cap)
        : [...prev.requiredCapabilities, cap],
    }));
  };

  const handleSave = async () => {
    const client = clientRef.current;
    if (!client) return;
    const slug = draft.name.trim().toLowerCase();
    if (!SLUG_RE.test(slug)) {
      setActionError("Role name must be 1–59 lowercase letters, digits, or hyphens (starting and ending alphanumeric).");
      return;
    }
    const timeoutVal = draft.timeoutSeconds.trim();
    let parsedTimeout: number | null = null;
    if (timeoutVal !== "") {
      const n = Number(timeoutVal);
      if (!Number.isInteger(n) || n <= 0) {
        setActionError("Timeout must be a positive integer in seconds.");
        return;
      }
      parsedTimeout = n;
    }

    const tags = draft.tagsText
      .split(",")
      .map((t) => t.trim())
      .filter(Boolean);

    const payload: PutRoleRequest = {
      description: draft.description.trim(),
      promptKey: draft.promptKey.trim() || null,
      spaceId: draft.spaceId || null,
      tags,
      routing: {
        requiredCapabilities: draft.requiredCapabilities,
        preferredExecutorKind: draft.preferredExecutorKind || null,
        preferredWorkerId: draft.preferredWorkerId || null,
      },
      execution: {
        preferredModel: draft.preferredModel.trim() || null,
        completionPolicy: draft.completionPolicy || undefined,
        timeoutSeconds: parsedTimeout,
      },
    };

    setSaving(true);
    setActionError(null);
    try {
      const saved = await client.putRole(slug, payload);
      setRoles((prev) => {
        const next = prev.filter((r) => r.name !== saved.name);
        next.push(saved);
        next.sort((a, b) => a.name.localeCompare(b.name));
        return next;
      });
      setSelectedName(saved.name);
      setCreating(false);
      setEditing(false);
    } catch (err: unknown) {
      setActionError(describeHubError(err, "Failed to save Role."));
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async (name: string) => {
    const client = clientRef.current;
    if (!client) return;
    setSaving(true);
    setActionError(null);
    try {
      await client.deleteRole(name);
      setRoles((prev) => {
        const next = prev.filter((r) => r.name !== name);
        setSelectedName(next[0]?.name ?? null);
        return next;
      });
      setConfirmDelete(false);
      setEditing(false);
    } catch (err: unknown) {
      setActionError(describeHubError(err, "Failed to delete Role."));
    } finally {
      setSaving(false);
    }
  };

  const cliSnippet = selectedRole ? `myrlet submit --role ${selectedRole.name} --title "..." --prompt "..."` : "";

  return (
    <Dialog
      onClose={onClose}
      className="prompts-modal roles-modal"
      label="Roles"
      initialFocus={closeRef}
      returnFocus={returnFocusRef}
    >
      <header className="prompts-modal-header">
        <div className="prompts-modal-heading">
          <Shield size={16} strokeWidth={1.8} aria-hidden="true" />
          <div className="prompts-modal-title-group">
            <h2 className="prompts-modal-title">Roles</h2>
            <p className="prompts-modal-sub">
              Static Task blueprints resolved at submit time. Editing a Role never changes existing Tasks.
            </p>
          </div>
        </div>
        <div className="prompts-modal-header-actions">
          {canManage && (
            <button
              type="button"
              className="button button-sm button-primary"
              onClick={startCreate}
              disabled={saving}
            >
              <Plus size={13} aria-hidden="true" />
              <span>New Role</span>
            </button>
          )}
          <button
            type="button"
            className="icon-button"
            aria-label="Refresh Roles"
            title="Refresh"
            onClick={() => void loadData()}
            disabled={loading}
          >
            <RefreshCw size={15} className={loading ? "spin" : undefined} aria-hidden="true" />
          </button>
          <button
            ref={closeRef}
            type="button"
            className="icon-button"
            aria-label="Close Roles"
            onClick={onClose}
          >
            <X size={16} aria-hidden="true" />
          </button>
        </div>
      </header>

      {error && (
        <div className="alert alert-error hub-surface-alert" role="alert">
          <span>{error}</span>
          <button type="button" className="button button-sm" onClick={() => void loadData()}>
            Retry
          </button>
        </div>
      )}

      <div className="prompts-modal-body">
        <aside className="prompts-scope-rail roles-rail" aria-label="Role list">
          {loading && roles.length === 0 ? (
            <p className="hub-empty-hint">Loading Roles…</p>
          ) : roles.length === 0 ? (
            <div className="hub-empty-hint">
              <p>No Role blueprints configured yet.</p>
              {canManage && (
                <button type="button" className="button button-sm" onClick={startCreate}>
                  Create first Role
                </button>
              )}
            </div>
          ) : (
            <ul className="roles-list" role="listbox" aria-label="Configured Roles">
              {roles.map((role) => {
                const active = !creating && role.name === selectedName;
                return (
                  <li key={role.name}>
                    <button
                      type="button"
                      className="roles-list-item"
                      data-active={active || undefined}
                      aria-selected={active}
                      onClick={() => selectRole(role.name)}
                    >
                      <span className="roles-list-name mono">{role.name}</span>
                      <span className="roles-list-meta">
                        {role.spaceId && <span className="hub-pill">{role.spaceId}</span>}
                        {role.promptKey && <span className="hub-pill hub-pill-accent">{role.promptKey}</span>}
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </aside>

        <section className="prompts-preview-pane roles-detail-pane">
          {actionError && (
            <div className="alert alert-error hub-surface-alert" role="alert">
              <span>{actionError}</span>
            </div>
          )}

          {editing ? (
            <form
              className="roles-form"
              onSubmit={(e) => {
                e.preventDefault();
                void handleSave();
              }}
            >
              <div className="roles-form-header">
                <h3>{creating ? "Create Role Blueprint" : `Edit Role · ${draft.name}`}</h3>
                <div className="roles-form-actions">
                  <button type="button" className="button button-sm button-ghost" onClick={cancelEdit} disabled={saving}>
                    Cancel
                  </button>
                  <button type="submit" className="button button-sm button-primary" disabled={saving}>
                    {saving ? "Saving…" : "Save Role"}
                  </button>
                </div>
              </div>

              <div className="roles-form-grid">
                <label className="roles-field">
                  <span>Role name (slug)</span>
                  <input
                    type="text"
                    className="input mono"
                    value={draft.name}
                    disabled={!creating}
                    placeholder="e.g. frontend-reviewer"
                    onChange={(e) => setDraft({ ...draft, name: e.target.value })}
                    required
                  />
                  <small>Automatically adds tag <code>role:{draft.name.trim() || "<name>"}</code> on submit.</small>
                </label>

                <label className="roles-field">
                  <span>Default Space</span>
                  <select
                    className="input"
                    value={draft.spaceId}
                    onChange={(e) => setDraft({ ...draft, spaceId: e.target.value })}
                  >
                    <option value="">None (caller chooses Space)</option>
                    {spaces.map((s) => (
                      <option key={s.id} value={s.id}>{s.name} ({s.id})</option>
                    ))}
                  </select>
                </label>

                <label className="roles-field roles-field-full">
                  <span>Description</span>
                  <input
                    type="text"
                    className="input"
                    value={draft.description}
                    placeholder="What this Role is designed to run"
                    onChange={(e) => setDraft({ ...draft, description: e.target.value })}
                  />
                </label>

                <label className="roles-field">
                  <span>Linked Named Prompt</span>
                  <select
                    className="input"
                    value={draft.promptKey}
                    onChange={(e) => setDraft({ ...draft, promptKey: e.target.value })}
                  >
                    <option value="">None</option>
                    {namedPrompts.map((p) => (
                      <option key={p.id} value={p.id}>{p.id}</option>
                    ))}
                  </select>
                  <small>Composed ahead of the Task prompt at submit time.</small>
                </label>

                <label className="roles-field">
                  <span>Default Tags (comma separated)</span>
                  <input
                    type="text"
                    className="input mono"
                    value={draft.tagsText}
                    placeholder="review, web, ui"
                    onChange={(e) => setDraft({ ...draft, tagsText: e.target.value })}
                  />
                </label>

                <label className="roles-field">
                  <span>Preferred Harness</span>
                  <select
                    className="input"
                    value={draft.preferredExecutorKind}
                    onChange={(e) => setDraft({ ...draft, preferredExecutorKind: e.target.value as ExecutorKind | "" })}
                  >
                    <option value="">Worker default</option>
                    <option value="claude">Claude Code</option>
                    <option value="codex">Codex</option>
                    <option value="pi">Pi</option>
                    <option value="process">Process</option>
                  </select>
                </label>

                <label className="roles-field">
                  <span>Preferred Model</span>
                  <input
                    type="text"
                    className="input mono"
                    value={draft.preferredModel}
                    placeholder="e.g. claude-sonnet-4"
                    onChange={(e) => setDraft({ ...draft, preferredModel: e.target.value })}
                  />
                </label>

                <label className="roles-field">
                  <span>Completion Policy</span>
                  <select
                    className="input"
                    value={draft.completionPolicy}
                    onChange={(e) => setDraft({ ...draft, completionPolicy: e.target.value as ExecutionCompletionPolicy | "" })}
                  >
                    <option value="">Default (auto)</option>
                    <option value="auto">Auto close on settle</option>
                    <option value="manual">Manual close (multi-round)</option>
                  </select>
                </label>

                <label className="roles-field">
                  <span>Preferred Worker</span>
                  <select
                    className="input"
                    value={draft.preferredWorkerId}
                    onChange={(e) => setDraft({ ...draft, preferredWorkerId: e.target.value })}
                  >
                    <option value="">Any eligible Worker</option>
                    {workers.map((w) => (
                      <option key={w.workerId} value={w.workerId}>
                        {w.name || w.workerId}
                      </option>
                    ))}
                  </select>
                </label>

                <label className="roles-field">
                  <span>Timeout (seconds)</span>
                  <input
                    type="number"
                    min={1}
                    className="input mono"
                    value={draft.timeoutSeconds}
                    placeholder="Optional"
                    onChange={(e) => setDraft({ ...draft, timeoutSeconds: e.target.value })}
                  />
                </label>

                {capabilities.length > 0 && (
                  <div className="roles-field roles-field-full">
                    <span>Required Capabilities</span>
                    <div className="roles-cap-chips">
                      {capabilities.map((cap) => {
                        const checked = draft.requiredCapabilities.includes(cap.name);
                        return (
                          <button
                            key={cap.name}
                            type="button"
                            className="hub-chip-toggle"
                            data-selected={checked || undefined}
                            aria-pressed={checked}
                            onClick={() => toggleCapability(cap.name)}
                          >
                            {cap.name}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>
            </form>
          ) : selectedRole ? (
            <div className="roles-detail">
              <div className="roles-detail-head">
                <div>
                  <h3 className="roles-detail-title mono">{selectedRole.name}</h3>
                  {selectedRole.description && (
                    <p className="roles-detail-desc">{selectedRole.description}</p>
                  )}
                </div>
                {canManage && (
                  <div className="roles-detail-actions">
                    <button type="button" className="button button-sm" onClick={() => startEdit(selectedRole)}>
                      Edit
                    </button>
                    {confirmDelete ? (
                      <span className="roles-confirm-delete">
                        <button
                          type="button"
                          className="button button-sm button-danger"
                          disabled={saving}
                          onClick={() => void handleDelete(selectedRole.name)}
                        >
                          Confirm delete
                        </button>
                        <button
                          type="button"
                          className="button button-sm button-ghost"
                          onClick={() => setConfirmDelete(false)}
                        >
                          Cancel
                        </button>
                      </span>
                    ) : (
                      <button
                        type="button"
                        className="button button-sm button-ghost"
                        aria-label={`Delete role ${selectedRole.name}`}
                        onClick={() => setConfirmDelete(true)}
                      >
                        <Trash2 size={14} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                )}
              </div>

              <dl className="roles-spec-grid">
                <div>
                  <dt>Default Space</dt>
                  <dd>{selectedRole.spaceId ?? <span className="text-muted">Caller decides</span>}</dd>
                </div>
                <div>
                  <dt>Linked Named Prompt</dt>
                  <dd className="mono">{selectedRole.promptKey ?? <span className="text-muted">None</span>}</dd>
                </div>
                <div>
                  <dt>Harness / Model</dt>
                  <dd className="mono">
                    {selectedRole.routing.preferredExecutorKind ?? "default"}
                    {selectedRole.execution.preferredModel ? ` · ${selectedRole.execution.preferredModel}` : ""}
                  </dd>
                </div>
                <div>
                  <dt>Completion Policy</dt>
                  <dd>{selectedRole.execution.completionPolicy ?? "auto"}</dd>
                </div>
                <div>
                  <dt>Required Capabilities</dt>
                  <dd>
                    {selectedRole.routing.requiredCapabilities?.length ? (
                      <span className="roles-tag-row">
                        {selectedRole.routing.requiredCapabilities.map((c) => (
                          <span key={c} className="hub-pill mono">{c}</span>
                        ))}
                      </span>
                    ) : (
                      <span className="text-muted">None</span>
                    )}
                  </dd>
                </div>
                <div>
                  <dt>Tags (with auto tag)</dt>
                  <dd>
                    <span className="roles-tag-row">
                      <span className="hub-pill hub-pill-accent mono">role:{selectedRole.name}</span>
                      {selectedRole.tags.map((t) => (
                        <span key={t} className="hub-pill mono">{t}</span>
                      ))}
                    </span>
                  </dd>
                </div>
                <div>
                  <dt>Updated</dt>
                  <dd className="tabular">{formatCompactDateTime(selectedRole.updatedAtMs)}</dd>
                </div>
              </dl>

              <div className="roles-cli-box">
                <span className="roles-cli-label">Submit with this Role</span>
                <div className="roles-cli-row">
                  <code className="mono">{cliSnippet}</code>
                  <button
                    type="button"
                    className="icon-button"
                    aria-label="Copy submit command"
                    onClick={() => {
                      onCopyText("Role submit command", cliSnippet);
                      setCopiedCmd(true);
                      window.setTimeout(() => setCopiedCmd(false), 1200);
                    }}
                  >
                    {copiedCmd ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                  </button>
                </div>
              </div>
            </div>
          ) : (
            <div className="hub-empty-hint">
              Select a Role from the list or create a new blueprint.
            </div>
          )}
        </section>
      </div>
    </Dialog>
  );
}
