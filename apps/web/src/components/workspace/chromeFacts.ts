/**
 * Pure Workspace navigation chrome facts: connection wording, projection tabs,
 * fleet counts, focus binding and roving-tabindex step.
 */

import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { ALL_TASKS } from "../../model/taskSpaces";
import type { WorkerRecord } from "../../api/types";
import type { ConnectionStatus } from "../../state/useHub";
import type { WorkspaceProjection } from "../../model/workspaceMode";
import { isWorkerOnline } from "../../model/workerPresence";
import type { slotMix } from "../../model/dispatch";

export const FINDER_SHORTCUT = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘K" : "Ctrl+K";

export const CONNECTION_LABELS: Readonly<Record<ConnectionStatus, string>> = {
  connected: "Hub live",
  connecting: "Connecting to Hub…",
  reconnecting: "Hub reconnecting…",
  disconnected: "Hub disconnected",
};

/** Projection order is the tab order; Arrow keys wrap at each end. */
export const PROJECTIONS: readonly { readonly id: WorkspaceProjection; readonly label: string }[] = [
  { id: "topology", label: "Topology" },
  { id: "workers", label: "By Worker" },
];

/** Worker count and slot wording shown in the By Worker tab tooltip and telemetry ribbon. */
export interface FleetSummary {
  readonly workerTooltip: string;
  readonly workerSummary: string;
  readonly workerAriaSummary: string;
  readonly workerState: "online" | "offline" | "unknown";
}

export function fleetSummary(
  workers: readonly WorkerRecord[],
  mix: ReturnType<typeof slotMix>,
  connection: ConnectionStatus,
): FleetSummary {
  const onlineWorkerCount = workers.filter(isWorkerOnline).length;
  const workerTotalLabel = `${onlineWorkerCount}/${workers.length}`;
  const offlineCount = workers.filter(w => w.approval === "approved" && !w.online && !w.revoked).length;
  const pendingWorkerCount = workers.filter((w) => !w.revoked && w.approval === "pending").length;
  const slotText = mix.slots ? `${mix.occupied}/${mix.slots} slots occupied` : "Slot capacity unavailable";
  const pendingLabel = pendingWorkerCount > 0 ? ` · ${pendingWorkerCount} pending approval` : "";
  const workerTooltip = `${CONNECTION_LABELS[connection]} · ${workerTotalLabel} Workers online · ${slotText}${pendingLabel}${mix.slots ? ` · ${mix.label}` : ""}`;
  const nonHealthy = connection !== "connected";
  return {
    workerTooltip,
    workerSummary: offlineCount && !nonHealthy
      ? `${offlineCount} ${offlineCount === 1 ? "worker" : "workers"} offline`
      : `Workers ${workerTotalLabel}`,
    workerAriaSummary: `Workers ${workerTotalLabel}`,
    workerState: nonHealthy ? "unknown" : onlineWorkerCount ? "online" : "offline",
  };
}

/** Display name of the active Space scope, falling back to the raw id. */
export function spaceScopeLabel(currentSpace: string | null, spaces: readonly TaskSpaceSummary[]): string {
  return currentSpace === ALL_TASKS ? "All Tasks"
    : spaces.find(space => space.id === currentSpace)?.name ?? currentSpace ?? "No Space";
}

/** Roving tabindex: the next projection id for a keyboard event, or `null` when unhandled. */
export function nextProjectionId(
  current: WorkspaceProjection,
  focused: WorkspaceProjection | null,
  key: string,
): WorkspaceProjection | null {
  if (!["ArrowRight", "ArrowLeft", "Home", "End"].includes(key)) return null;
  const currentIndex = PROJECTIONS.findIndex(entry => entry.id === (focused ?? current));
  const nextIndex =
    key === "Home"
      ? 0
      : key === "End"
        ? PROJECTIONS.length - 1
        : (currentIndex + (key === "ArrowRight" ? 1 : -1) + PROJECTIONS.length) % PROJECTIONS.length;
  return PROJECTIONS[nextIndex]?.id ?? null;
}
