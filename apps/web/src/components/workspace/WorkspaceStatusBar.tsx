/** The workspace footer: connection, Worker presence, and the visible counts. */

import type { RefObject } from "react";

import type { WorkerRecord } from "../../api/types";
import { isWorkerOnline } from "../../model/workerPresence";
import type { ConnectionStatus } from "../../state/useHub";
import type { AtlasBoardMeta } from "../TaskGraphView";

const CONNECTION_LABELS: Readonly<Record<ConnectionStatus, string>> = {
  connected: "Connected",
  reconnecting: "Reconnecting",
  connecting: "Connecting",
  disconnected: "Disconnected",
};

export function WorkspaceStatusBar({
  elementRef,
  connection,
  workers,
  boardMode,
  atlasMeta,
  matchedCount,
  loadedCount,
  totalTasks,
  tasksTruncated,
  lastSyncedAtMs = null,
}: {
  readonly elementRef?: RefObject<HTMLElement | null>;
  readonly connection: ConnectionStatus;
  readonly workers: readonly WorkerRecord[];
  readonly boardMode: boolean;
  readonly atlasMeta: AtlasBoardMeta;
  readonly matchedCount: number;
  readonly loadedCount: number;
  /** Hub-reported Task total; `null` when the Snapshot has not loaded. */
  readonly totalTasks?: number | null;
  /** The Snapshot itself is bounded below the Hub total. */
  readonly tasksTruncated?: boolean;
  /** Wall-clock timestamp of the latest applied Snapshot. */
  readonly lastSyncedAtMs?: number | null;
}) {
  const bounded = tasksTruncated && totalTasks != null;
  const loadedLabel = bounded ? `${loadedCount} / ${totalTasks} loaded (snapshot limit)` : `${loadedCount} loaded`;
  const syncedClock =
    lastSyncedAtMs === null
      ? null
      : new Date(lastSyncedAtMs).toLocaleTimeString([], {
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        });
  return (
    <footer
      ref={elementRef}
      className="workspace-status-bar"
      aria-label="Workspace status"
    >
      <div className="workspace-status-left">
        <span
          className="connection-dot"
          data-state={connection === "connected" ? "online" : "offline"}
          aria-hidden="true"
        />
        <span className="workspace-status-label">Hub {CONNECTION_LABELS[connection]}</span>
        <span className="workspace-status-divider" aria-hidden="true" />
        <span className="workspace-status-label">
          Workers {workers.filter((worker) => isWorkerOnline(worker)).length}/{workers.length} online
          {connection === "connected" ? "" : " (last known)"}
        </span>
        {syncedClock !== null ? (
          <>
            <span className="workspace-status-divider" aria-hidden="true" />
            <span className="workspace-status-label tabular">
              {connection === "connected" ? `Updated ${syncedClock}` : `Last observed ${syncedClock}`}
            </span>
          </>
        ) : null}
      </div>
      <div className="workspace-status-right tabular">
        {boardMode
          ? `${Math.max(0, atlasMeta.onCanvas - atlasMeta.context)} matching${
              atlasMeta.context ? ` · ${atlasMeta.context} retained context` : ""
            }${bounded ? ` · ${loadedCount} / ${totalTasks} loaded` : ""}`
          : !bounded && matchedCount === loadedCount
            ? `${matchedCount} matching`
            : `${matchedCount} matching · ${loadedLabel}`}
      </div>
    </footer>
  );
}
