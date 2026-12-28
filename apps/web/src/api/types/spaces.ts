import type { SpaceId, WorkerId } from "./ids";

export type SpaceAccessLevel = "read" | "collaborate";

export interface SpaceGrant {
  spaceId: SpaceId;
  workerId: WorkerId;
  level: SpaceAccessLevel;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface SpaceGrantList {
  spaceId: SpaceId;
  grants: SpaceGrant[];
}

export interface PutSpaceGrantRequest {
  level: SpaceAccessLevel;
}

export interface DeleteSpaceGrantResponse {
  spaceId: SpaceId;
  workerId: WorkerId;
  removed: boolean;
}

/** One persistent logical Space grouping Tasks. */
export interface Space {
  /** Stable ASCII-token identifier; immutable. */
  id: SpaceId;
  /** Operator-facing display name; not unique. */
  name: string;
  createdAtMs: number;
  updatedAtMs: number;
}

/** `GET /v1/spaces` response: the whole catalog, id-ordered by the Hub. */
export interface SpaceListResponse {
  spaces: Space[];
}

/** `POST /v1/spaces` request. */
export interface CreateSpaceRequest {
  id: SpaceId;
  name: string;
}

/** `PATCH /v1/spaces/{id}` request. */
export interface UpdateSpaceRequest {
  name: string;
}

/** `DELETE /v1/spaces/{id}` response. */
export interface DeleteSpaceResponse {
  id: SpaceId;
  removed: boolean;
}

type DocumentAuthor =
  | { kind: "admin" }
  | { kind: "worker"; workerId: WorkerId };

/** Coordinator-only Markdown slot (`hub:memory`, `space:<id>:board`, `space:<id>:memory`). */
export interface DocumentRecord {
  id: string;
  spaceId: SpaceId | null;
  markdown: string;
  revision: number;
  updatedBy: DocumentAuthor | null;
  updatedAtMs: number | null;
}

export interface PutDocumentRequest {
  markdown: string;
  expectedRevision: number;
}

export interface DocumentRevision {
  revision: number;
  markdown: string;
  updatedBy: DocumentAuthor | null;
  savedAtMs: number;
}

export interface DocumentRevisionsResponse {
  revisions: DocumentRevision[];
}
