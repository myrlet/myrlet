/**
 * The two presentations of the single workspace. `board` is the home view.
 *
 * Kept in `model/` so state hooks and components can share the one definition
 * without one importing the other's module.
 */

export type WorkspaceMode = "board" | "list";
