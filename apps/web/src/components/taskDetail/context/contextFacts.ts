/**
 * Pure Task context derivations: measured-time breakdown ticks, token usage
 * summary and execution detail rows. Nothing here invents a missing measure.
 */

import type { RunEndOutcome, TokenUsage } from "../../../api/types";
import { RUN_END_OUTCOME_LABELS, formatDurationMs } from "../../../format";
import { tokenCount } from "../../../model/triage";
import { formatTokens } from "../TokenUsage";

interface TimeBreakdownPart {
  readonly label: string;
  readonly ms: number;
  readonly color: string;
  readonly pct: number;
}

export interface TimeBreakdown {
  readonly totalMs: number;
  readonly ticks: readonly string[];
  readonly parts: readonly TimeBreakdownPart[];
}

/** Observed timing spans the Workbench already derived for the Task. */
export interface TaskTimingSpans {
  readonly queue: number | null;
  readonly wait: number | null;
  readonly tools: number | null;
}

const TICK_COUNT = 28;

function allocateTicks(parts: readonly { color: string; ms: number }[], totalMs: number): string[] {
  const ticks: string[] = [];
  let assigned = 0;
  parts.forEach((part, index) => {
    const share = index === parts.length - 1
      ? Math.max(1, TICK_COUNT - assigned)
      : Math.max(1, Math.round((part.ms / totalMs) * TICK_COUNT));
    const count = Math.min(share, TICK_COUNT - assigned);
    for (let i = 0; i < count; i++) ticks.push(part.color);
    assigned += count;
  });
  return ticks;
}

/**
 * Measured time split for the context card. Only spans with a real duration
 * appear, and fewer than two visible parts stay unrendered.
 */
export function timeBreakdown(activeMs: number, timing: TaskTimingSpans | undefined): TimeBreakdown | null {
  const rawParts: { label: string; ms: number; color: string }[] = [];
  const toolsMs = timing?.tools != null && timing.tools > 0 ? Math.min(timing.tools, activeMs) : 0;
  const execMs = Math.max(0, activeMs - toolsMs);
  if (execMs > 0) {
    rawParts.push({ label: "Model / I/O", ms: execMs, color: "var(--status-running-fg)" });
  }
  if (toolsMs > 0) {
    rawParts.push({ label: "Tools", ms: toolsMs, color: "var(--usage-output)" });
  }
  if (timing?.wait != null && timing.wait > 0) {
    rawParts.push({ label: "Idle", ms: timing.wait, color: "var(--status-idle-fg)" });
  }
  if (timing?.queue != null && timing.queue > 0) {
    rawParts.push({ label: "Before claim", ms: timing.queue, color: "var(--border-strong)" });
  }
  const rawTotal = rawParts.reduce((sum, part) => sum + part.ms, 0);
  const parts = rawParts.filter((part) => part.ms >= 1000 || (rawTotal > 0 && part.ms / rawTotal >= 0.01));
  if (parts.length < 2) return null;
  const totalMs = parts.reduce((sum, part) => sum + part.ms, 0);
  return {
    totalMs,
    ticks: allocateTicks(parts, totalMs),
    parts: parts.map((part) => ({ ...part, pct: Math.round((part.ms / totalMs) * 100) })),
  };
}

export interface TokenUsageSummary {
  readonly tokens: number | null;
  readonly summary: string | null;
  readonly cacheHitPct: number | null;
}

/** Reported usage summary; missing counters stay absent rather than zero. */
export function tokenUsageSummary(usage: TokenUsage | null | undefined): TokenUsageSummary {
  const tokens = tokenCount(usage);
  const hasCache = usage?.cacheReadTokens != null || usage?.cacheWriteTokens != null;
  const totalInput = usage ? (usage.inputTokens ?? 0) + (usage.cacheReadTokens ?? 0) + (usage.cacheWriteTokens ?? 0) : 0;
  const cacheHitPct = usage?.cacheReadTokens != null && totalInput > 0
    ? Math.round((usage.cacheReadTokens / totalInput) * 100)
    : null;
  const summary = tokens === null ? (hasCache ? "Cache only" : null) : `${formatTokens(tokens)} tok`;
  return { tokens, summary, cacheHitPct };
}

export interface ExecChip {
  readonly label: string;
  readonly value: string;
  readonly mono?: boolean;
}

/** Execution detail rows shown under the context cards. */
export function executionChips(input: {
  readonly endOutcome: RunEndOutcome | null | undefined;
  readonly toolsMs: number | null | undefined;
  readonly hasTimeBreakdown: boolean;
  readonly timeout: string | null;
  readonly preferredModel: string | null | undefined;
  readonly requiredCapabilities: readonly string[];
}): ExecChip[] {
  const chips: (ExecChip | null)[] = [
    input.endOutcome ? { label: "Outcome", value: RUN_END_OUTCOME_LABELS[input.endOutcome] } : null,
    !input.hasTimeBreakdown && input.toolsMs != null && input.toolsMs > 0
      ? { label: "Tool time", value: formatDurationMs(input.toolsMs)! }
      : null,
    input.timeout ? { label: "Timeout", value: input.timeout } : null,
    input.preferredModel ? { label: "Pref model", value: input.preferredModel, mono: true } : null,
    input.requiredCapabilities.length > 0
      ? { label: "Cap", value: input.requiredCapabilities.join(", "), mono: true }
      : null,
  ];
  return chips.filter((chip): chip is ExecChip => chip !== null);
}

/** The Role blueprint tag carried on the Task, if any. */
export function roleTagOf(tags: readonly string[] | null | undefined): string | null {
  return tags?.find((tag) => tag.startsWith("role:"))?.slice("role:".length) ?? null;
}

/** A trimmed Harness session id, or `null` when none was reported. */
export function sessionIdOf(run: { readonly sessionId?: string | null } | null | undefined): string | null {
  return run?.sessionId?.trim() || null;
}
