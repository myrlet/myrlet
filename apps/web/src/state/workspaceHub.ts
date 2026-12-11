/** The slice of `useHub` the authenticated workspace composes. */

import type { useHub } from "./useHub";

export type WorkspaceHub = Pick<
  ReturnType<typeof useHub>,
  | "connection"
  | "session"
  | "eventCursor"
  | "snapshot"
  | "tasks"
  | "workers"
  | "selectedTaskId"
  | "selectedTask"
  | "selectedTree"
  | "detailLoading"
  | "detailError"
  | "selectTask"
  | "retrySelected"
  | "clearDetailError"
  | "refresh"
  | "disconnect"
  | "logout"
  | "logoutError"
  | "logoutPending"
  | "clearLogoutError"
  | "enrollmentCode"
  | "issuingCode"
  | "createEnrollmentCode"
  | "rotateWorker"
  | "revokeWorker"
  | "approveWorker"
  | "updateWorker"
  | "fetchWorkerDetail"
  | "capabilities"
  | "spaces"
  | "spacesError"
  | "settings"
  | "settingsError"
  | "adminAuthorization"
  | "updateSecurityTrust"
  | "clientRef"
  | "activityHint"
> &
  Partial<
    Pick<
      ReturnType<typeof useHub>,
      | "watchPreviewActivity"
      | "lastSyncedAtMs"
      | "fetchWorkerMetricsHistory"
      | "setMetricsVisible"
    >
  >;
