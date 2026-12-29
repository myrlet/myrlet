/**
 * Admin Spaces settings dialog (a modal over the workspace).
 *
 * Spaces are logical Task groupings managed by the Hub. An Admin lists them,
 * creates a Space (stable ID + display name), renames an existing Space, and
 * deletes an unreferenced non-default Space. A non-Admin session keeps the
 * readable list without write controls. The list is never edited locally;
 * every mutation re-reads the Hub catalog.
 */

import { Button } from "../shared/ui/Button";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import { describeHubError } from "../api/errors";
import { HubApiError } from "../api/http";
import type { Space } from "../api/types";
import { useSettingsDraft, SettingsDialog } from "../shared/ui/SettingsDialog";
import { useInlineConfirmation } from "../shared/ui/useInlineConfirmation";
import { SpaceCatalog, type SpaceDraft } from "./SpaceCatalog";

export interface SpacesPanelProps {
  readonly open: boolean;
  readonly revision?: number;
  readonly onClose: () => void;
  readonly client: HubClient | null;
  /** Space catalog writes are Admin-only; the list itself is read-only otherwise. */
  readonly canManage: boolean;
  readonly taskCountsBySpace?: ReadonlyMap<string, number>;
  readonly onInspectWorkers?: (spaceId: string) => void;
  readonly onMutated?: () => void;
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
}

type SpaceAction = "create" | "rename" | "delete";

function describeSpaceError(error: unknown, action: SpaceAction): string {
  if (error instanceof HubApiError && error.status === 409) {
    if (action === "create") {
      return "A Space with this ID already exists.";
    }
    if (action === "delete") {
      if (/protected|general/i.test(error.message)) {
        return "The default general Space cannot be deleted.";
      }
      return "This Space is still referenced by Tasks or Schedules, or is a Role’s default Space (SPACE_IN_USE).";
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
  taskCountsBySpace,
  onInspectWorkers,
  onMutated,
  returnFocusRef,
}: SpacesPanelProps) {
  const formErrorId = useId();
  const idInputRef = useRef<HTMLInputElement | null>(null);

  const [spaces, setSpaces] = useState<Space[]>([]);
  const [loading, setLoading] = useState(true);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const [newId, setNewId] = useState("");
  const [newName, setNewName] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [editing, setEditing] = useState<SpaceDraft | null>(null);
  const deletion = useInlineConfirmation<string>(busy !== null);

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
    setCatalogError(null);
    do {
      read.again = false;
      try {
        const response = await client.listSpaces();
        if (inFlight.current !== read) return;
        setSpaces(response.spaces);
        setLoading(false);
        setCatalogError(null);
      } catch (cause) {
        if (inFlight.current !== read) return;
        setLoading(false);
        setCatalogError(describeHubError(cause, "Spaces could not be loaded."));
      }
    } while (read.again);
    inFlight.current = null;
  }, [client]);

  useEffect(() => {
    if (!open) return;
    setNewId("");
    setNewName("");
    setFormError(null);
    setEditing(null);
    deletion.close();
    void load();
    return () => {
      inFlight.current = null;
    };
  }, [deletion.close, open, load]);

  const lastRevision = useRef(revision);
  useEffect(() => {
    if (open && lastRevision.current !== revision) void load();
    lastRevision.current = revision;
  }, [open, load, revision]);

  useEffect(() => {
    if (!canManage || !spaces.some(space => space.id === deletion.value)) deletion.close();
    else deletion.cancelRef.current?.closest(".settings-confirm")?.scrollIntoView?.({ block: "nearest" });
  }, [canManage, spaces, deletion.value, deletion.close, deletion.cancelRef]);

  const renamed = editing && spaces.find(space => space.id === editing.id)?.name !== editing.name;
  const draft = useSettingsDraft(Boolean(newId || newName || renamed));

  if (!open) {
    return null;
  }

  const mutate = async (action: SpaceAction, id: string): Promise<void> => {
    if (!client) return;
    const name = action === "create" ? newName.trim() : editing?.name.trim() ?? "";
    if (action === "create" && (!id || !name)) {
      setFormError("A Space needs both an ID and a display name.");
      return;
    }
    if (action === "rename" && !name) {
      setFormError("Space display name must not be empty.");
      return;
    }
    setBusy(action === "create" ? action : `${action}:${id}`);
    setFormError(null);
    try {
      if (action === "create") {
        await client.createSpace({ id, name });
        setNewId("");
        setNewName("");
      } else if (action === "rename") {
        await client.updateSpace(id, { name });
        setEditing(null);
      } else {
        setCatalogError(null);
        deletion.close();
        await client.deleteSpace(id);
      }
      await load();
      onMutated?.();
    } catch (cause) {
      const message = describeSpaceError(cause, action);
      if (action === "delete") setCatalogError(message);
      else setFormError(message);
    } finally {
      setBusy(null);
    }
  };

  return (
    <SettingsDialog label="Spaces" onClose={onClose} beforeLeave={draft.beforeLeave} returnFocus={returnFocusRef}
      initialFocus={canManage ? idInputRef : undefined} busy={loading} onRefresh={() => void load()}
      description="Logical Task groupings managed by the Hub. Explicit per-Worker Space grants are edited in Workers.">
      <div className="dialog-body">
        {canManage ? (
          <form
            className="flex flex-col gap-4"
            aria-label="Add Space"
            onSubmit={(event) => {
              event.preventDefault();
              void mutate("create", newId.trim());
            }}
          >
            <div className="field-group flex flex-col gap-2">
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
                aria-describedby={formError ? formErrorId : undefined}
                aria-invalid={formError ? true : undefined}
                disabled={busy !== null}
              />
            </div>

            <div className="field-group flex flex-col gap-2">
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
                disabled={busy !== null}
              />
            </div>

            {formError ? (
              <p id={formErrorId} className="settings-hint settings-hint-error" role="alert">
                {formError}
              </p>
            ) : null}

            <div className="flex justify-end">
              <Button type="submit" variant="primary" size="sm" disabled={busy !== null}>
                {busy === "create" ? "Adding…" : "Add space"}
              </Button>
            </div>
          </form>
        ) : formError ? (
          <p id={formErrorId} className="settings-hint settings-hint-error" role="alert">
            {formError}
          </p>
        ) : null}

        {catalogError && <p className="settings-hint settings-hint-error" role="alert">{catalogError}</p>}
        <SpaceCatalog
          spaces={spaces}
          loading={loading}
          canManage={canManage}
          taskCountsBySpace={taskCountsBySpace}
          onInspectWorkers={onInspectWorkers && (id => draft.beforeLeave(() => onInspectWorkers(id)))}
          busy={busy}
          editing={editing}
          onEdit={setEditing}
          onRename={(id) => void mutate("rename", id)}
          deletion={deletion}
          onRemove={(id) => void mutate("delete", id)}
        />
      </div>
      {draft.confirmation}
    </SettingsDialog>
  );
}
