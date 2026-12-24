import { formatCount } from "../../format";
import type { TaskPresentation } from "../../model/taskPresentation";
import { tokenCount } from "../../model/triage";
import { harnessName } from "../workers/WorkerInventory";

/** Facts for the interactive wrapper's accessible name, in reading order. */
export function taskCardAriaParts(
  presentation: TaskPresentation,
  extras: {
    readonly descendants?: number;
    readonly descendantFinished?: number;
    readonly dependencies?: number;
    readonly slotLabel?: string | null;
  } = {},
): string[] {
  const parts = [presentation.title, presentation.statusLabel];
  if (presentation.priority !== "normal") parts.push(`${presentation.priority} priority`);
  if (presentation.handle) {
    parts.push(`@${presentation.handle}`);
  }
  if (extras.descendants !== undefined && extras.descendants > 0) {
    parts.push(`${formatCount(extras.descendants)} ${extras.descendants === 1 ? "descendant" : "descendants"}`);
  }
  if (extras.descendantFinished !== undefined && extras.descendants !== undefined && extras.descendants > 0) {
    parts.push(`${formatCount(extras.descendantFinished)} finished`);
  }
  if (extras.dependencies !== undefined && extras.dependencies > 0) {
    parts.push(`${formatCount(extras.dependencies)} ${extras.dependencies === 1 ? "dependency" : "dependencies"}`);
  }
  if (presentation.signal.ariaText !== presentation.statusLabel) {
    parts.push(presentation.signal.ariaText);
  }
  if (presentation.worker.kind === "assigned") {
    parts.push(presentation.worker.title);
  } else if (presentation.worker.kind === "preferred") {
    parts.push(`Preferred Worker ${presentation.worker.label}, not assigned`);
  } else if (presentation.worker.kind === "unclaimed" && !presentation.routingPending) {
    parts.push("Unclaimed");
  }
  if (presentation.executorKind) {
    parts.push(`${presentation.executorPreferred ? "Preferred Harness" : "Harness"} ${harnessName(presentation.executorKind)}`);
  }
  if (presentation.runModel) parts.push(`Model ${presentation.runModel}`);
  if (presentation.roundNumber !== null) parts.push(`Round ${presentation.roundNumber}`);
  else if (presentation.observedRounds > 1) parts.push(`${presentation.observedRounds} rounds`);
  const tokens = tokenCount(presentation.usage);
  if (tokens !== null) parts.push(`${formatCount(tokens)} reported tokens`);
  const plan = presentation.currentPlan;
  if (plan) {
    parts.push(plan.knownSteps ? `${plan.completedSteps} of ${plan.knownSteps} steps this round` : "No steps reported this round");
    if (presentation.currentStep) parts.push(presentation.currentStep);
  }
  if (extras.slotLabel) {
    parts.push(extras.slotLabel);
  }
  parts.push(`Updated ${presentation.relativeTime}`);
  return parts;
}
