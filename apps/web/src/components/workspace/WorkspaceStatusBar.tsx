/** The workspace footer: connection, Worker presence + slots, and visible counts. */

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
  const onlineWorkers = workers.filter((worker) => isWorkerOnline(worker));
  const totalSlots = onlineWorkers.reduce((sum, worker) => sum + (worker.inventory?.slots ?? 0), 0);
  const occupiedSlots = onlineWorkers.reduce(
    (sum, worker) => sum + worker.activeTasks,
    0,
  );
  const bounded = tasksTruncated && totalTasks != null;
  const partialLoad = loadedCount < matchedCount;
  const loadedLabel = bounded
    ? `${loadedCount} / ${totalTasks} loaded`
    : `${loadedCount} loaded`;
  const syncedClock =
    lastSyncedAtMs === null
      ? null
      : new Date(lastSyncedAtMs).toLocaleTimeString([], {
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        });

  const rightText = boardMode
    ? `${matchedCount} matching${
        atlasMeta.context ? ` · ${atlasMeta.context} retained context` : ""
      }${bounded || partialLoad ? ` · ${loadedLabel}` : ""}`
    : `${matchedCount} matching${bounded || partialLoad ? ` · ${loadedLabel}` : ""}`;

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
        <span className="workspace-status-label tabular">
          Workers {onlineWorkers.length}/{workers.length} online
          {totalSlots > 0 ? ` (${occupiedSlots}/${totalSlots} slots)` : ""}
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
      <div className="workspace-status-right tabular">{rightText}</div>
    </footer>
  );
}
