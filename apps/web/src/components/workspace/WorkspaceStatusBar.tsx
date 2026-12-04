/** The workspace footer: connection, Worker presence, and the visible counts. */

import type { WorkerRecord } from "../../api/types";
import { isWorkerOnline } from "../../model/workerPresence";
import type { ConnectionStatus } from "../../state/useHub";
import type { AtlasBoardMeta } from "../TaskGraphView";

const CONNECTION_LABELS: Readonly<Record<ConnectionStatus, string>> = {
  connected: "已连接",
  reconnecting: "重连中",
  connecting: "连接中",
  disconnected: "已断开",
};

export function WorkspaceStatusBar({
  connection,
  workers,
  boardMode,
  atlasMeta,
  matchedCount,
  loadedCount,
}: {
  readonly connection: ConnectionStatus;
  readonly workers: readonly WorkerRecord[];
  readonly boardMode: boolean;
  readonly atlasMeta: AtlasBoardMeta;
  readonly matchedCount: number;
  readonly loadedCount: number;
}) {
  return (
    <footer className="workspace-status-bar" aria-label="Workspace status">
      <div className="workspace-status-left">
        <span
          className="connection-dot"
          data-state={connection === "connected" ? "online" : "offline"}
          aria-hidden="true"
        />
        <span className="workspace-status-label">Hub {CONNECTION_LABELS[connection]}</span>
        <span className="workspace-status-divider" aria-hidden="true" />
        <span className="workspace-status-label">
          Workers {workers.filter((worker) => isWorkerOnline(worker)).length}/{workers.length} 在线
        </span>
      </div>
      <div className="workspace-status-right tabular">
        {boardMode
          ? `${Math.max(0, atlasMeta.onCanvas - atlasMeta.context)} 匹配${
              atlasMeta.context ? ` · ${atlasMeta.context} 关联上下文` : ""
            }${atlasMeta.archived ? ` · ${atlasMeta.archived} 已归档` : ""}`
          : `${matchedCount} 条匹配 · ${loadedCount} 已加载`}
      </div>
    </footer>
  );
}
