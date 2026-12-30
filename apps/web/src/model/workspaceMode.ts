export type WorkspaceProjection = "topology" | "list";
export const LIST_GROUPS = ["worker", "role", "status"] as const;
export type ListGroup = typeof LIST_GROUPS[number];
export const DEFAULT_GROUP: ListGroup = "status";
