/** The workspace footer: connection, Worker presence, and the visible counts. */

import type { RefObject } from "react";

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
  elementRef,
  connection,
  workers,
  boardMode,
  atlasMeta,
  matchedCount,
  loadedCount,
  totalTasks,
  tasksTruncated,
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
}) {
  const bounded = tasksTruncated && totalTasks != null;
  const loadedLabel = bounded ? `${loadedCount} / ${totalTasks} 已加载（快照上限）` : `${loadedCount} 已加载`;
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
          Workers {workers.filter((worker) => isWorkerOnline(worker)).length}/{workers.length} 在线
        </span>
      </div>
      <div className="workspace-status-right tabular">
        {boardMode
          ? `${Math.max(0, atlasMeta.onCanvas - atlasMeta.context)} 匹配${
              atlasMeta.context ? ` · ${atlasMeta.context} 关联上下文` : ""
            }${bounded ? ` · ${loadedCount} / ${totalTasks} 已加载` : ""}`
          : `${matchedCount} 条匹配 · ${loadedLabel}`}
      </div>
    </footer>
  );
}
