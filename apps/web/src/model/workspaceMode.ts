/**
 * Workspace presentation modes and projections.
 *
 * - `WorkspaceMode`: `"board"` (active projection surface) vs `"list"` (`⌘K` overlay).
 * - `WorkspaceProjection`: `"topology"` (infinite 2D canvas) vs `"workers"` (Worker Slots swimlanes).
 */

export type WorkspaceMode = "board" | "list";

export type WorkspaceProjection = "topology" | "workers";
