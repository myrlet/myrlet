/**
 * Reasoning display accessors and metadata. Provider display summaries stay
 * distinct from emitted reasoning text, and metadata only aggregates when
 * every member reported the value.
 */

import type { ActivityItem, ReasoningData } from "../../../api/types";
import { formatDurationMs } from "../../../format";

/**
 * The provider-designated display summary of a reasoning block, or `null` when the Harness
 * supplied none. A blank value is not display text, so it is treated as absent rather than
 * rendered as an empty summary.
 */
export function reasoningSummary(data: ReasoningData): string | null {
  const text = data.displaySummary;
  if (text == null || text.trim() === "") return null;
  return text;
}

/**
 * Non-redacted reasoning text the provider emitted, or `null` when none was supplied. This is
 * deliberately separate from the provider-designated `displaySummary`.
 */
export function reasoningText(data: ReasoningData): string | null {
  const text = data.text;
  if (text == null || text.trim() === "") return null;
  return text;
}

/** A reasoning block with neither provider display summary nor emitted non-redacted text. */
export function isMetadataOnlyReasoning(item: ActivityItem): boolean {
  return (
    item.kind === "reasoning" &&
    reasoningSummary(item.data) === null &&
    reasoningText(item.data) === null
  );
}

/** Duration and token estimate of a reasoning block, in a stable display order. */
export function reasoningMeta(
  data: ReasoningData,
  options?: { omitDuration?: boolean },
): string[] {
  const parts = [
    options?.omitDuration ? null : formatDurationMs(data.durationMs),
    data.estimatedTokens == null ? null : `~${data.estimatedTokens} tokens`,
  ];
  return parts.filter((part): part is string => part != null);
}

/** Total metadata of a compact reasoning group only when every member reported that value. */
export function reasoningGroupMeta(items: readonly ActivityItem[]): string[] {
  const reasoning = items.filter(
    (item): item is Extract<ActivityItem, { kind: "reasoning" }> => item.kind === "reasoning",
  );
  if (reasoning.length === 0 || reasoning.length !== items.length) return [];
  const durations = reasoning.map((item) => item.data.durationMs);
  const tokens = reasoning.map((item) => item.data.estimatedTokens);
  const completeDurations = durations.every(
    (value): value is number => typeof value === "number" && Number.isFinite(value) && value >= 0,
  );
  const completeTokens = tokens.every(
    (value): value is number => typeof value === "number" && Number.isFinite(value) && value >= 0,
  );
  const parts: string[] = [];
  if (completeDurations) {
    const total = durations.reduce((sum, value) => sum + value, 0);
    parts.push(formatDurationMs(total) ?? "");
  }
  if (completeTokens) {
    const total = tokens.reduce((sum, value) => sum + value, 0);
    parts.push(`~${total} tokens`);
  }
  return parts.filter((part) => part !== "");
}
