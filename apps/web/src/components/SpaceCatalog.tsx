import { ArrowUpRight, FolderKanban } from "lucide-react";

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
  return (
    <>
      <div className="settings-list-head">
        <FolderKanban size={14} aria-hidden="true" />
        <span className="field-label">Catalog ({spaces.length})</span>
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
                        onKeyDown={(event) => {
                          if (event.key === "Escape") {
                            event.preventDefault();
                            event.stopPropagation();
                            onEdit(null);
                          }
                        }}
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
                        {space.name}{" "}
                        <span className="mono text-muted">{space.id}</span>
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

                {!isEditing && (
                  <>
                    <div
                      className="settings-row-confirm"
                      style={isConfirmingDelete ? { display: "none" } : undefined}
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
                            onClick={() => {
                              deletion.close();
                              onEdit({ id: space.id, name: space.name });
                            }}
                            disabled={rowBusy}
                          >
                            Rename
                          </Button>
                          {!isGeneral && (
                            <Button
                              variant="ghost"
                              onClick={(event) => {
                                onEdit(null);
                                deletion.open(space.id, event.currentTarget);
                              }}
                              disabled={rowBusy}
                            >
                              Delete
                            </Button>
                          )}
                        </>
                      )}
                    </div>
                    {canManage && isConfirmingDelete && (
                      <div
                        className="settings-row-confirm"
                        role="group"
                        aria-label={`Confirm delete ${space.id}`}
                        onKeyDown={deletion.onKeyDown}
                      >
                        <Button
                          ref={deletion.cancelRef}
                          size="sm"
                          onClick={deletion.cancel}
                          disabled={rowBusy}
                        >
                          Cancel
                        </Button>
                        <Button
                          size="sm" variant="danger"
                          onClick={() => onRemove(space.id)}
                          disabled={rowBusy}
                        >
                          Confirm delete
                        </Button>
                      </div>
                    )}
                  </>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </>
  );
}
