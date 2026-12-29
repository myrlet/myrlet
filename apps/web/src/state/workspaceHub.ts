/** The slice of `useHub` the authenticated workspace composes. */

import type { useHub } from "./useHub";

export type WorkspaceHub = Pick<
  ReturnType<typeof useHub>,
  | "connection"
  | "session"
  | "refreshRevision"
  | "workerRevision"
  | "archiveRevision"
  | "accessRevision"
  | "inboxRevision"
  | "spaceRevision"
  | "failSession"
  | "snapshot"
  | "tasks"
  | "workers"
  | "selectedTask"
  | "selectedTree"
  | "detailLoading"
  | "detailError"
  | "selectTask"
  | "retrySelected"
  | "clearDetailError"
  | "refresh"
  | "refreshSnapshot"
  | "notificationAlerts"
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
  | "spacesLoading"
  | "reloadSpaces"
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
      | "invalidateCardsRef"
      | "lastSyncedAtMs"
    >
  >;
