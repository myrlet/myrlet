import { CircleAlert, WifiOff } from "lucide-react";
import type { ConnectionStatus } from "../../state/useHub";
import { CONNECTION_LABELS } from "./chromeFacts";

/** Connection and Space catalog notices under the Workspace navigation bar. */
export function WorkspaceNotices({
  nonHealthy,
  connection,
  spacesError,
  onReconnect,
}: {
  readonly nonHealthy: boolean;
  readonly connection: ConnectionStatus;
  readonly spacesError: string | null;
  readonly onReconnect?: () => void;
}) {
  if (!nonHealthy && !spacesError) return null;
  return (
    <div className="workspace-notices" role="status">
      {nonHealthy && (
        <span className="workspace-health" data-state={connection}>
          <WifiOff size={13} aria-hidden />
          {CONNECTION_LABELS[connection]} · Showing last known data
          {connection === "disconnected" && onReconnect && (
            <button type="button" className="bench-copy ml-2" onClick={onReconnect}>
              Reconnect
            </button>
          )}
        </span>
      )}
      {spacesError && (
        <span className="workspace-catalog-error" title={spacesError}>
          <CircleAlert size={13} aria-hidden />
          Space catalog unavailable. Showing Task Spaces.
        </span>
      )}
    </div>
  );
}
