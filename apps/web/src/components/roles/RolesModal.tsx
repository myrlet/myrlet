import { useEffect, useRef, useState, type RefObject } from "react";
import { Copy, RefreshCw, Shield, X } from "lucide-react";
import type { HubClient } from "../../api/client";
import type { RoleRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError } from "../../api/http";
import { formatCompactDateTime } from "../../format";
import { Dialog } from "../../shared/ui/Dialog";

export function RolesModal({ clientRef, returnFocusRef, onClose, onCopyText }: {
  clientRef: RefObject<HubClient | null>;
  returnFocusRef?: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
  onCopyText: (label: string, text: string) => void;
}) {
  const closeRef = useRef<HTMLButtonElement>(null);
  const [roles, setRoles] = useState<RoleRecord[]>([]);
  const [selection, selectRole] = useState<string>();
  const [version, refresh] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setLoading(true);
    setError("");
    clientRef.current?.listRoles(signal).then(page => {
      if (!signal.aborted) setRoles(page.roles);
    }).catch(err => {
      if (signal.aborted) return;
      setRoles([]);
      setError(err instanceof HubApiError && err.status === 404 ? "Roles are unavailable on this Hub." : describeHubError(err, "Could not load Roles."));
    }).finally(() => { if (!signal.aborted) setLoading(false); });
    return () => controller.abort();
  }, [clientRef, version]);
  const selectedRole = roles.find(role => role.name === selection) ?? roles[0];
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
              Read-only blueprints · Manage Roles with the CLI or Owner Agent.
            </p>
          </div>
        </div>
        <div className="prompts-modal-header-actions">
          <button
            type="button"
            className="icon-button"
            aria-label="Refresh Roles"
            title="Refresh"
            onClick={() => refresh(v => v + 1)}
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
          <button type="button" className="button button-sm" onClick={() => refresh(v => v + 1)}>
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
              {!error && <p>No Role blueprints configured yet.</p>}
            </div>
          ) : (
            <ul className="roles-list" aria-label="Configured Roles">
              {roles.map((role) => {
                const active = role.name === selectedRole?.name;
                return (
                  <li key={role.name}>
                    <button
                      type="button"
                      className="roles-list-item"
                      data-active={active || undefined}
                      aria-pressed={active}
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
          {selectedRole ? (
            <div className="roles-detail">
              <div className="roles-detail-head">
                <div>
                  <h3 className="roles-detail-title mono">{selectedRole.name}</h3>
                  {selectedRole.description && (
                    <p className="roles-detail-desc">{selectedRole.description}</p>
                  )}
                </div>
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
                    onClick={() => onCopyText("Role submit command", cliSnippet)}
                  >
                    <Copy size={14} aria-hidden="true" />
                  </button>
                </div>
              </div>
            </div>
          ) : null}
        </section>
      </div>
    </Dialog>
  );
}
