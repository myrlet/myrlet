import { CircleAlert, RefreshCw, WifiOff } from "lucide-react";
import { Button } from "../../shared/ui/Button";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { CONNECTION_LABELS } from "./chromeFacts";

type NoticeHub = Pick<WorkspaceHub,
  | "connection" | "snapshot" | "spacesError" | "spacesLoading" | "reloadSpaces"
  | "logoutError" | "logoutPending" | "logout" | "clearLogoutError"
>;

/** Stream recovery is automatic. A catalog retry only re-reads the catalog. */
export function WorkspaceNotices({ hub }: { readonly hub: NoticeHub }) {
  const { connection, spacesError, logoutError } = hub;
  const ConnectionIcon = connection === "disconnected" ? WifiOff : RefreshCw;
  return (
    <>
      <div className="workspace-notices" role="status" aria-atomic="true">
        {connection !== "connected" && (
          <span className="workspace-health">
            <ConnectionIcon size={16} aria-hidden />
            <span>{CONNECTION_LABELS[connection]}</span>
            {hub.snapshot && <span>Stale Worker and Execution data</span>}
          </span>
        )}
        {spacesError && (
          <span className="workspace-catalog-error">
            <CircleAlert size={16} aria-hidden />
            Space catalog unavailable
            {connection === "connected" && (
              <Button size="sm" disabled={hub.spacesLoading} onClick={() => void hub.reloadSpaces()}>
                {hub.spacesLoading ? "Retrying…" : "Retry catalog"}
              </Button>
            )}
          </span>
        )}
      </div>
      {logoutError && (
        <div className="alert alert-error workspace-logout-error" role="alert">
          <span className="workspace-logout-error-text">{logoutError}</span>
          <Button size="sm" onClick={() => void hub.logout()} disabled={hub.logoutPending}>
            Retry sign-out
          </Button>
          <Button size="sm" variant="ghost" onClick={hub.clearLogoutError}>Dismiss</Button>
        </div>
      )}
    </>
  );
}
