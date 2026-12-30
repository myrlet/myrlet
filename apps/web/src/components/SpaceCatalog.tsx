import { ArrowUpRight, FolderKanban } from "lucide-react";
import { useEffect, useId, useRef } from "react";

import type { Space } from "../api/types";
import { formatTimestamp } from "../format";
import { Button } from "../shared/ui/Button";
import { SettingsListSkeleton } from "../shared/ui/Skeleton";
import type { InlineConfirmation } from "../shared/ui/useInlineConfirmation";

export type SpaceDraft = Pick<Space, "id" | "name">;

export function SpaceCatalog({
  spaces, loading, canManage, taskCountsBySpace, onInspectWorkers, busy, editing, onEdit, onRename, deletion, onRemove,
}: {
  spaces: readonly Space[];
  loading: boolean;
  canManage: boolean;
  taskCountsBySpace?: ReadonlyMap<string, number>;
  onInspectWorkers?: (spaceId: string) => void;
  busy: string | null;
  editing: SpaceDraft | null;
  onEdit: (draft: SpaceDraft | null) => void;
  onRename: (spaceId: string) => void;
  deletion: InlineConfirmation<string>;
  onRemove: (spaceId: string) => void;
}) {
  const warningId = useId();
  const heading = useRef<HTMLHeadingElement>(null);
  const renameTrigger = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    if (!editing && !busy) {
      renameTrigger.current?.focus();
      renameTrigger.current = null;
    }
  }, [editing, busy]);

  return (
    <>
      <div className="settings-list-head">
        <FolderKanban size={14} aria-hidden="true" />
        <h3 className="field-label" ref={heading} tabIndex={-1}>Catalog ({spaces.length})</h3>
      </div>

      {spaces.length === 0 && loading ? (
        <SettingsListSkeleton label="Loading spaces…" />
      ) : spaces.length === 0 ? (
        <p className="settings-hint">No Spaces reported by the Hub.</p>
      ) : (
        <ul className="settings-rows">
          {spaces.map((space) => {
            const isGeneral = space.id === "general";
            const isEditing = editing?.id === space.id;
            const taskCount = taskCountsBySpace?.get(space.id) ?? 0;
            const isConfirmingDelete = deletion.value === space.id;
            const rowBusy = busy === `rename:${space.id}` || busy === `delete:${space.id}`;
            return (
              <li key={space.id} className="settings-row">
                <div className="settings-row-body">
                  {isEditing ? (
                    <form
                      className="space-rename-form"
                      onKeyDown={(event) => {
                        if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
                        event.preventDefault();
                        event.stopPropagation();
                        onEdit(null);
                      }}
                      onSubmit={(event) => {
                        event.preventDefault();
                        onRename(space.id);
                      }}
                    >
                      <input
                        type="text"
                        className="input"
                        aria-label={`New name for ${space.id}`}
                        value={editing.name}
                        onChange={(event) => onEdit({ id: space.id, name: event.target.value })}
                        disabled={rowBusy}
                        autoFocus
                      />
                      <Button type="submit" variant="primary" size="sm" disabled={rowBusy}>
                        Save
                      </Button>
                      <Button
                        size="sm"
                        onClick={() => onEdit(null)}
                        disabled={rowBusy}
                      >
                        Cancel
                      </Button>
                    </form>
                  ) : (
                    <>
                      <span className="settings-row-name">
                        {space.name}
                        {space.name.toLowerCase() !== space.id.toLowerCase() && (
                          <>{" "}<span className="mono text-muted">{space.id}</span></>
                        )}
                        {isGeneral && <span className="lane-count">Default</span>}
                        {taskCountsBySpace && (
                          <span className="lane-count tabular">
                            {taskCount} {taskCount === 1 ? "task" : "tasks"}
                          </span>
                        )}
                      </span>
                      {space.updatedAtMs > 0 && (
                        <span className="settings-row-created">
                          updated {formatTimestamp(space.updatedAtMs)}
                        </span>
                      )}
                    </>
                  )}
                </div>

                <div
                  className="settings-row-confirm"
                  style={isEditing || isConfirmingDelete ? { display: "none" } : undefined}
                >
                  {onInspectWorkers && (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => onInspectWorkers(space.id)}
                    >
                      Workers <ArrowUpRight size={12} aria-hidden />
                    </Button>
                  )}
                  {canManage && (
                    <>
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={(event) => {
                          renameTrigger.current = event.currentTarget;
                          deletion.close();
                          onEdit({ id: space.id, name: space.name });
                        }}
                        disabled={busy !== null || !!editing}
                      >
                        Rename
                      </Button>
                      {!isGeneral && (
                        <Button
                          variant="ghost"
                          size="sm"
                          onClick={(event) => {
                            deletion.open(space.id, event.currentTarget);
                          }}
                          disabled={busy !== null || !!editing}
                        >
                          Delete
                        </Button>
                      )}
                    </>
                  )}
                </div>
              </li>
            );
          })}
        </ul>
      )}
      {canManage && deletion.value && spaces.some(space => space.id === deletion.value) && (
        <div className="settings-row-confirm settings-confirm" role="group"
          aria-label={`Confirm delete ${deletion.value}`} onKeyDown={deletion.onKeyDown}>
          <p id={warningId}>Delete <strong>{deletion.value}</strong>? This permanently deletes its Space Prompt, Worker grants,
            Board and Memory documents and their revisions, and Space messages.
            Tasks, Schedules or a Role using this Space as its default can block deletion.</p>
          <div className="flex gap-2">
            <Button ref={deletion.cancelRef} aria-describedby={warningId} size="sm" onClick={deletion.cancel} disabled={busy !== null}>
              Cancel
            </Button>
            <Button size="sm" variant="danger" onClick={() => {
              if (!deletion.value) return;
              heading.current?.focus();
              onRemove(deletion.value);
            }} disabled={busy !== null}>Confirm delete</Button>
          </div>
        </div>
      )}
    </>
  );
}
