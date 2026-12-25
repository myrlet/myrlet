import "../shared/ui/settings-dialog.css";
/**
 * Admin Capabilities settings page (a modal over the workspace).
 *
 * Capabilities are Admin-managed Hub data: a name for an environment constraint a
 * Harness cannot remove by itself. An Admin lists them, adds one (name plus a
 * description of what an operator can verify), and removes one. A non-Admin
 * session (for example an Owner) keeps the readable list but sees no writes. A
 * removal the Hub refuses because an unfinished Task still requires the name is
 * stated plainly; the list is never edited locally, only re-read from the Hub.
 */

import { Button, IconButton } from "../shared/ui/Button";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { RefreshCw, X } from "lucide-react";

import { HubApiError } from "../api/http";
import { describeHubError } from "../api/errors";
import type { Capability, WorkerRecord } from "../api/types";
import { formatRelativeTime, formatTimestamp } from "../format";
import type { CapabilitiesState } from "../state/useCapabilities";
import { Dialog } from "../shared/ui/Dialog";
import { useInlineConfirmation } from "../shared/ui/useInlineConfirmation";

export interface CapabilitiesPanelProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly capabilities: CapabilitiesState;
  /** Capability writes are Admin-only; the list itself is read-only otherwise. */
  readonly canManage: boolean;
  readonly workers?: readonly WorkerRecord[];
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
}

/** The Hub refuses a duplicate name or a name still required by an unfinished Task. */
function describeCapabilityError(error: unknown, action: "add" | "remove"): string {
  if (error instanceof HubApiError && error.status === 409) {
    return action === "remove"
      ? "A Task that has not finished still requires this capability, so it cannot be removed yet."
      : "A capability with this name already exists.";
  }
  if (error instanceof HubApiError) {
    if (/must match/i.test(error.message)) {
      return "Capability names may use lowercase letters, digits, and dashes only (1–32 characters).";
    }
    return error.message;
  }
  return describeHubError(error, "The capability command could not be completed.");
}

export function CapabilitiesPanel({
  open,
  onClose,
  capabilities,
  canManage,
  workers = [],
  returnFocusRef,
}: CapabilitiesPanelProps) {
  const { capabilities: list, loading, error, reload, create, remove } = capabilities;
  const titleId = useId();
  const formErrorId = useId();
  const nameRef = useRef<HTMLInputElement | null>(null);

  const workerCountByCapability = useMemo(() => {
    const map = new Map<string, number>();
    for (const worker of workers) {
      for (const cap of worker.inventory?.capabilities ?? []) {
        map.set(cap, (map.get(cap) ?? 0) + 1);
      }
    }
    return map;
  }, [workers]);

  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [busy, setBusy] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);

  useEffect(() => {
    if (!open) {
      return;
    }
    setName("");
    setDescription("");
    setFormError(null);
    setRemoving(null);
    void reload();
  }, [open, reload]);

  if (!open) {
    return null;
  }

  const submit = async (): Promise<void> => {
    const trimmedName = name.trim();
    const trimmedDescription = description.trim();
    if (trimmedName === "" || trimmedDescription === "") {
      setFormError("A capability needs both a name and a description.");
      return;
    }
    setBusy(true);
    setFormError(null);
    try {
      await create({ name: trimmedName, description: trimmedDescription });
      setName("");
      setDescription("");
    } catch (createError) {
      setFormError(describeCapabilityError(createError, "add"));
    } finally {
      setBusy(false);
    }
  };

  const removeCapability = async (target: string): Promise<void> => {
    setRemoving(target);
    setFormError(null);
    try {
      await remove(target);
    } catch (removeError) {
      setFormError(describeCapabilityError(removeError, "remove"));
    } finally {
      setRemoving(null);
    }
  };

  return (
    <Dialog label="Capabilities" onClose={onClose} initialFocus={nameRef} returnFocus={returnFocusRef}>
        <div className="dialog-header">
          <div className="dialog-heading">
            <h2 className="dialog-title" id={titleId}>
              Capabilities
            </h2>
            <p className="dialog-description">
              A capability names an environment constraint a Harness cannot remove by itself.
              Tasks may require a listed name; Workers report the ones they provide.
            </p>
          </div>
          <div className="flex items-center gap-1">
            <IconButton
              label="Refresh capabilities"
              title="Refresh capabilities"
              disabled={loading}
              onClick={() => void reload()}
            >
              <RefreshCw size={14} aria-hidden="true" />
            </IconButton>
            <IconButton
              label="Close capabilities"
              onClick={onClose}
            >
              <X size={16} aria-hidden="true" />
            </IconButton>
          </div>
        </div>

        <div className="dialog-body">
          {canManage ? (
            <form
              className="capability-add"
              aria-label="Add a capability"
              onSubmit={(event) => {
                event.preventDefault();
                void submit();
              }}
            >
              <label className="field">
                <span className="field-label">Name</span>
                <input
                  ref={nameRef}
                  className="input input-mono"
                  value={name}
                  placeholder="xcode"
                  maxLength={32}
                  disabled={busy}
                  aria-invalid={formError !== null ? "true" : undefined}
                  aria-describedby={formError !== null ? formErrorId : undefined}
                  onChange={(event) => setName(event.target.value)}
                />
              </label>
              <label className="field">
                <span className="field-label">Description</span>
                <input
                  className="input"
                  value={description}
                  placeholder="Xcode is installed and its license is accepted"
                  maxLength={256}
                  disabled={busy}
                  onChange={(event) => setDescription(event.target.value)}
                />
              </label>
              <div className="capability-add-actions">
                <Button
                  type="submit"
                  size="sm" variant="primary"
                  aria-busy={busy ? "true" : undefined}
                  disabled={busy || name.trim() === "" || description.trim() === ""}
                >
                  {busy ? "Adding…" : "Add capability"}
                </Button>
              </div>
            </form>
          ) : (
            <p className="detail-empty" role="status">
              Read-only: Admin authority is required to change capabilities.
            </p>
          )}

          {formError ? (
            <div id={formErrorId} className="alert alert-error" role="alert">
              <span>{formError}</span>
            </div>
          ) : null}

          <div className="settings-list-head">
            <h3 className="detail-section-title">Listed capabilities</h3>
            <span className="header-spacer" />
            {loading ? <span className="detail-refreshing">Loading…</span> : null}
          </div>

          {error ? (
            <div className="alert alert-error" role="alert">
              <span>{error}</span>
            </div>
          ) : null}

          {list === null ? (
            /* The list container keeps a stable height while it loads, so the
               dialog never jumps vertically under the reader's cursor. */
            <div className="settings-rows" aria-busy="true" aria-label="Loading capabilities">
              {[0, 1, 2].map((index) => (
                <div className="capability-skeleton-row" key={index}>
                  <span className="skeleton-line" data-width="30%" />
                  <span className="skeleton-line" data-width="70%" />
                </div>
              ))}
              {error === null ? null : <p className="detail-empty">The list is unavailable.</p>}
            </div>
          ) : list.length === 0 ? (
            <p className="detail-empty settings-rows">
              No capabilities are listed. Tasks cannot require one until you add it.
            </p>
          ) : (
            <ul className="settings-rows" aria-label="Listed capabilities">
              {list.map((capability) => (
                <CapabilityRow
                  key={capability.name}
                  capability={capability}
                  workerCount={workerCountByCapability.get(capability.name) ?? 0}
                  busy={removing === capability.name}
                  canRemove={canManage}
                  onRemove={() => {
                    void removeCapability(capability.name);
                  }}
                />
              ))}
            </ul>
          )}
        </div>
    </Dialog>
  );
}

function CapabilityRow({
  capability,
  workerCount = 0,
  busy,
  canRemove,
  onRemove,
}: {
  readonly capability: Capability;
  readonly workerCount?: number;
  readonly busy: boolean;
  readonly canRemove: boolean;
  readonly onRemove: () => void;
}) {
  const {
    value: pendingRemove,
    cancelRef: cancelRemoveRef,
    open: openRemoveConfirm,
    cancel: cancelRemoveConfirm,
    close: closeRemoveConfirm,
    onKeyDown: removeConfirmKeyDown,
  } = useInlineConfirmation<true>(busy);
  const confirming = pendingRemove !== null;

  return (
    <li className="settings-row" data-capability={capability.name}>
      <div className="settings-row-body">
        <span className="settings-row-name mono">{capability.name}</span>
        <span className="settings-row-description">{capability.description}</span>
        <span
          className="settings-row-created tabular"
          title={`Added ${formatTimestamp(capability.createdAtMs)}`}
        >
          Added {formatRelativeTime(capability.createdAtMs)}
          {workerCount > 0 ? ` · ${workerCount} ${workerCount === 1 ? "worker" : "workers"}` : ""}
        </span>
      </div>
      {canRemove ? (
        <Button
          size="sm" variant="danger"
          aria-label={`Remove capability ${capability.name}`}
          aria-busy={busy ? "true" : undefined}
          disabled={busy}
          style={confirming ? { display: "none" } : undefined}
          onClick={(event) => openRemoveConfirm(true, event.currentTarget)}
        >
          {busy ? "Removing…" : "Remove"}
        </Button>
      ) : null}
      {confirming && canRemove ? (
        <div
          className="settings-row-confirm"
          role="group"
          aria-label={`Confirm remove ${capability.name}`}
          onKeyDown={removeConfirmKeyDown}
        >
          <Button
            ref={cancelRemoveRef}
            size="sm"
            disabled={busy}
            onClick={cancelRemoveConfirm}
          >
            Cancel
          </Button>
          <Button
            size="sm" variant="danger"
            aria-label={`Confirm remove capability ${capability.name}`}
            aria-busy={busy ? "true" : undefined}
            disabled={busy}
            onClick={() => {
              closeRemoveConfirm();
              onRemove();
            }}
          >
            {busy ? "Removing…" : "Confirm remove"}
          </Button>
        </div>
      ) : null}
    </li>
  );
}
