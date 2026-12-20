/**
 * Admin Spaces settings dialog (a modal over the workspace).
 *
 * Spaces are logical Task groupings managed by the Hub. An Admin lists them,
 * creates a Space (stable ID + display name), renames an existing Space, and
 * deletes an unreferenced non-default Space. A non-Admin session keeps the
 * readable list without write controls. The list is never edited locally;
 * every mutation re-reads the Hub catalog.
 */

import { useCallback, useEffect, useId, useRef, useState } from "react";
import type { RefObject } from "react";
import { FolderKanban, Loader2, RefreshCw, X } from "lucide-react";

import type { HubClient } from "../api/client";
import { describeHubError } from "../api/errors";
import { HubApiError } from "../api/http";
import type { Space } from "../api/types";
import { formatTimestamp } from "../format";
import { Dialog } from "../shared/ui/Dialog";
import { useInlineConfirmation } from "../shared/ui/useInlineConfirmation";

export interface SpacesPanelProps {
  readonly open: boolean;
  readonly revision?: number;
  readonly onClose: () => void;
  readonly client: HubClient | null;
  /** Space catalog writes are Admin-only; the list itself is read-only otherwise. */
  readonly canManage: boolean;
  readonly onMutated?: () => void;
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
}

function describeSpaceError(error: unknown, action: "create" | "rename" | "delete"): string {
  if (error instanceof HubApiError && error.status === 409) {
    if (action === "create") {
      return "A Space with this ID already exists.";
    }
    if (action === "delete") {
      if (/protected|general/i.test(error.message)) {
        return "The default general Space cannot be deleted.";
      }
      return "This Space is still referenced by Tasks or Schedules and cannot be deleted yet.";
    }
  }
  if (error instanceof HubApiError) {
    return error.message;
  }
  return describeHubError(error, "The Space command could not be completed.");
}

export function SpacesPanel({
  open,
  revision,
  onClose,
  client,
  canManage,
  onMutated,
  returnFocusRef,
}: SpacesPanelProps) {
  const titleId = useId();
  const formErrorId = useId();
  const idHintId = useId();
  const idInputRef = useRef<HTMLInputElement | null>(null);
  const closeRef = useRef<HTMLButtonElement | null>(null);

  const [spaces, setSpaces] = useState<Space[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [newId, setNewId] = useState("");
  const [newName, setNewName] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editingName, setEditingName] = useState("");
  const {
    value: confirmDeleteId,
    cancelRef: cancelDeleteRef,
    open: openDeleteConfirm,
    cancel: cancelDeleteConfirm,
    close: closeDeleteConfirm,
    onKeyDown: deleteConfirmKeyDown,
  } = useInlineConfirmation<string>(busy !== null);

  const inFlight = useRef<{ client: HubClient; again: boolean } | null>(null);
  const load = useCallback(async () => {
    if (!client) return;
    if (inFlight.current?.client === client) {
      inFlight.current.again = true;
      return;
    }
    const read = { client, again: false };
    inFlight.current = read;
    setLoading(true);
    setLoadError(null);
    do {
      read.again = false;
      try {
        const response = await client.listSpaces();
        if (inFlight.current !== read) return;
        setSpaces(response.spaces);
        setLoading(false);
        setLoadError(null);
      } catch (cause) {
        if (inFlight.current !== read) return;
        setLoading(false);
        setLoadError(describeHubError(cause, "Spaces could not be loaded."));
      }
    } while (read.again);
    inFlight.current = null;
  }, [client]);

  useEffect(() => {
    if (!open) return;
    setNewId("");
    setNewName("");
    setFormError(null);
    setEditingId(null);
    setEditingName("");
    closeDeleteConfirm();
    void load();
    return () => {
      inFlight.current = null;
    };
  }, [closeDeleteConfirm, open, load]);

  const lastRevision = useRef(revision);
  useEffect(() => {
    if (open && lastRevision.current !== revision) void load();
    lastRevision.current = revision;
  }, [open, load, revision]);

  if (!open) {
    return null;
  }

  const create = async (): Promise<void> => {
    if (!client) return;
    const trimmedId = newId.trim();
    const trimmedName = newName.trim();
    if (!trimmedId || !trimmedName) {
      setFormError("A Space needs both an ID and a display name.");
      return;
    }
    setBusy("create");
    setFormError(null);
    try {
      await client.createSpace({ id: trimmedId, name: trimmedName });
      setNewId("");
      setNewName("");
      await load();
      onMutated?.();
    } catch (cause) {
      setFormError(describeSpaceError(cause, "create"));
    } finally {
      setBusy(null);
    }
  };

  const rename = async (spaceId: string): Promise<void> => {
    if (!client) return;
    const trimmed = editingName.trim();
    if (!trimmed) {
      setFormError("Space display name must not be empty.");
      return;
    }
    setBusy(`rename:${spaceId}`);
    setFormError(null);
    try {
      await client.updateSpace(spaceId, { name: trimmed });
      setEditingId(null);
      setEditingName("");
      await load();
      onMutated?.();
    } catch (cause) {
      setFormError(describeSpaceError(cause, "rename"));
    } finally {
      setBusy(null);
    }
  };

  const remove = async (spaceId: string): Promise<void> => {
    if (!client) return;
    setBusy(`delete:${spaceId}`);
    closeDeleteConfirm();
    setFormError(null);
    try {
      await client.deleteSpace(spaceId);
      await load();
      onMutated?.();
    } catch (cause) {
      setFormError(describeSpaceError(cause, "delete"));
    } finally {
      setBusy(null);
    }
  };

  return (
    <Dialog
      label="Spaces"
      onClose={onClose}
      initialFocus={canManage ? idInputRef : closeRef}
      returnFocus={returnFocusRef}
    >
      <div className="dialog-header">
        <div className="dialog-heading">
          <h2 className="dialog-title" id={titleId}>
            Spaces
          </h2>
          <p className="dialog-description">
            Logical Task groupings managed by the Hub. Explicit per-Worker Space grants are edited in Workers.
          </p>
        </div>
        <button
          type="button"
          className="icon-button"
          aria-label="Refresh spaces"
          onClick={() => void load()}
          disabled={loading}
        >
          {loading ? (
            <Loader2 size={16} className="spin" aria-hidden="true" />
          ) : (
            <RefreshCw size={16} aria-hidden="true" />
          )}
        </button>
        <button
          ref={closeRef}
          type="button"
          className="icon-button"
          aria-label="Close spaces"
          onClick={onClose}
        >
          <X size={16} aria-hidden="true" />
        </button>
      </div>

      <div className="dialog-body">
        {loadError ? (
          <p className="settings-hint settings-hint-error" role="alert">
            {loadError}
          </p>
        ) : null}

        {canManage ? (
          <form
            className="capability-form"
            aria-label="Add Space"
            onSubmit={(event) => {
              event.preventDefault();
              void create();
            }}
          >
            <div className="field-group">
              <label className="field-label" htmlFor="space-id-input">
                Space ID
              </label>
              <input
                ref={idInputRef}
                id="space-id-input"
                type="text"
                className="input mono"
                placeholder="ops.release"
                value={newId}
                onChange={(event) => {
                  setNewId(event.target.value);
                  if (formError) setFormError(null);
                }}
                aria-describedby={formError ? `${idHintId} ${formErrorId}` : idHintId}
                aria-invalid={formError ? true : undefined}
                disabled={busy === "create"}
              />
              <span id={idHintId} className="settings-hint">
                Stable ASCII token up to 64 characters; immutable after creation.
              </span>
            </div>

            <div className="field-group">
              <label className="field-label" htmlFor="space-name-input">
                Display name
              </label>
              <input
                id="space-name-input"
                type="text"
                className="input"
                placeholder="Release Operations"
                value={newName}
                onChange={(event) => {
                  setNewName(event.target.value);
                  if (formError) setFormError(null);
                }}
                disabled={busy === "create"}
              />
            </div>

            {formError ? (
              <p id={formErrorId} className="settings-hint settings-hint-error" role="alert">
                {formError}
              </p>
            ) : null}

            <div className="capability-form-actions">
              <button type="submit" className="button button-primary button-sm" disabled={busy === "create"}>
                {busy === "create" ? "Adding…" : "Add space"}
              </button>
            </div>
          </form>
        ) : formError ? (
          <p id={formErrorId} className="settings-hint settings-hint-error" role="alert">
            {formError}
          </p>
        ) : null}

        <div className="capability-list-head">
          <FolderKanban size={14} aria-hidden="true" />
          <span className="field-label">Catalog ({spaces.length})</span>
        </div>

        {spaces.length === 0 && !loading ? (
          <p className="settings-hint">No Spaces reported by the Hub.</p>
        ) : (
          <ul className="capability-rows capability-rows-capability">
            {spaces.map((space) => {
              const isGeneral = space.id === "general";
              const isEditing = editingId === space.id;
              const isConfirmingDelete = confirmDeleteId === space.id;
              const rowBusy = busy === `rename:${space.id}` || busy === `delete:${space.id}`;
              return (
                <li key={space.id} className="capability-row">
                  <div className="capability-row-body">
                    {isEditing ? (
                      <form
                        className="space-rename-form"
                        onSubmit={(event) => {
                          event.preventDefault();
                          void rename(space.id);
                        }}
                      >
                        <input
                          type="text"
                          className="input"
                          aria-label={`New name for ${space.id}`}
                          value={editingName}
                          onChange={(event) => setEditingName(event.target.value)}
                          onKeyDown={(event) => {
                            if (event.key === "Escape") {
                              event.preventDefault();
                              event.stopPropagation();
                              setEditingId(null);
                              setEditingName("");
                            }
                          }}
                          disabled={rowBusy}
                          autoFocus
                        />
                        <button type="submit" className="button button-primary button-sm" disabled={rowBusy}>
                          Save
                        </button>
                        <button
                          type="button"
                          className="button button-sm"
                          onClick={() => {
                            setEditingId(null);
                            setEditingName("");
                          }}
                          disabled={rowBusy}
                        >
                          Cancel
                        </button>
                      </form>
                    ) : (
                      <>
                        <span className="capability-row-name">
                          {space.name}{" "}
                          <span className="mono text-muted">{space.id}</span>
                          {isGeneral && <span className="lane-count">Default</span>}
                        </span>
                        {space.updatedAtMs > 0 && (
                          <span className="capability-row-created">
                            updated {formatTimestamp(space.updatedAtMs)}
                          </span>
                        )}
                      </>
                    )}
                  </div>

                  {canManage && !isEditing && (
                    <>
                      <div
                        className="capability-row-confirm"
                        style={isConfirmingDelete ? { display: "none" } : undefined}
                      >
                        <button
                          type="button"
                          className="button button-ghost"
                          onClick={() => {
                            closeDeleteConfirm();
                            setEditingId(space.id);
                            setEditingName(space.name);
                          }}
                          disabled={rowBusy}
                        >
                          Rename
                        </button>
                        {!isGeneral && (
                          <button
                            type="button"
                            className="button button-ghost"
                            onClick={(event) => {
                              setEditingId(null);
                              openDeleteConfirm(space.id, event.currentTarget);
                            }}
                            disabled={rowBusy}
                          >
                            Delete
                          </button>
                        )}
                      </div>
                      {isConfirmingDelete && (
                        <div
                          className="capability-row-confirm"
                          role="group"
                          aria-label={`Confirm delete ${space.id}`}
                          onKeyDown={deleteConfirmKeyDown}
                        >
                          <button
                            ref={cancelDeleteRef}
                            type="button"
                            className="button button-sm"
                            onClick={cancelDeleteConfirm}
                            disabled={rowBusy}
                          >
                            Cancel
                          </button>
                          <button
                            type="button"
                            className="button button-sm button-danger"
                            onClick={() => void remove(space.id)}
                            disabled={rowBusy}
                          >
                            Confirm delete
                          </button>
                        </div>
                      )}
                    </>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>

      <div className="dialog-footer">
        <button type="button" className="button button-secondary" onClick={onClose}>
          Close
        </button>
      </div>
    </Dialog>
  );
}
