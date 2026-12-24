import type { TaskPresentation } from "../../model/taskPresentation";
import { tokenCount } from "../../model/triage";
import type { TileSize } from "../atlas/tiledLayout";
import type { TaskCardDensity } from "./CardBody";

export interface TaskCardLayout {
  readonly expanded: boolean;
  readonly detailed: boolean;
  readonly roomy: boolean;
  readonly quietRun: boolean;
  readonly planShown: boolean;
  readonly status: TaskPresentation["status"] | null;
  readonly showRound: boolean;
  readonly showResult: boolean;
  readonly showOutputs: boolean;
  readonly showHistory: boolean;
  readonly showMetrics: boolean;
  readonly facts: string | null;
}

/** Pure presentational layout flags for TaskCard, replacing scattered inline boolean expressions. */
export function deriveTaskCardLayout({
  model: m,
  density,
  tileSize,
  summaryOnly,
  slot,
}: {
  readonly model: TaskPresentation;
  readonly density?: TaskCardDensity;
  readonly tileSize?: TileSize;
  readonly summaryOnly?: boolean;
  readonly slot?: string | null;
}): TaskCardLayout {
  const expanded = density === "expanded";
  const detailed = expanded || density === "detail";
  const status = m.kind === "execution" ? m.status : null;
  const roomy = tileSize === "large";
  const quietRun = status === "running" && !m.currentPlan?.focus && !m.currentPlan?.remaining.length;
  const showContext = expanded && (status === "idle" || quietRun);
  const showRound = expanded && !!m.lastRound;
  const showResult = showContext || (status === "idle" && detailed && !!slot);
  const showOutputs = roomy && showContext && (m.totalArtifacts > 0 || m.links.length > 0);
  const showHistory = Boolean((status === "cancelled" || (summaryOnly && status === "finished")) && m.progress.knownSteps > 0);
  const planShown = showHistory || !!m.stateFacts;
  const showMetrics =
    m.kind === "execution" &&
    density !== "compact" &&
    (status === "running" || detailed || tokenCount(m.usage) !== null || (!planShown && m.observedRounds > 1));
  const steps = !showHistory && m.progress.knownSteps > 0 && `${m.progress.completedSteps}/${m.progress.knownSteps} steps`;

  let facts: string | null = null;
  if (status === "finished") {
    const duration = showMetrics && m.activeTime === m.duration ? null : m.duration;
    facts = [steps, duration].filter(Boolean).join(" · ");
  }
  if (status === "cancelled" && showHistory) {
    facts = m.signal.text;
  }

  return {
    expanded,
    detailed,
    roomy,
    quietRun,
    planShown,
    status,
    showRound,
    showResult,
    showOutputs,
    showHistory,
    showMetrics,
    facts,
  };
}
