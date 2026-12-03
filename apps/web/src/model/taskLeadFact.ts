/**
 * Bounded, source-labeled lead facts for the desktop Task surfaces.
 *
 * The Inspector puts one fact first so an operator can read the Task without
 * scanning every supporting section. Every value is a Hub or
 * Harness fact: a Result excerpt is the actual recorded Markdown, a Progress
 * step is the Harness's own observation, and a missing Result is stated as
 * missing. Nothing here infers a verdict, parses a domain-specific blocker, or
 * fetches a per-card detail.
 */

import type { ProgressSummary, StepStatus, TaskRecord } from "../api/types";
import {
  CANCEL_STATE_LABELS,
  TASK_STATUS_META,
  formatCount,
  formatProgressCounts,
} from "../format";
import { displayCancelReason } from "./taskContext";

export type LeadFactSource = "result" | "harness" | "hub";

export type LeadFactKind = "result" | "progress" | "summary" | "status" | "cancel";

export interface TaskLeadFact {
  readonly source: LeadFactSource;
  /** Uppercase source label shown beside the fact (HUB, HARNESS RESULT, ...). */
  readonly sourceLabel: string;
  readonly kind: LeadFactKind;
  /** The status or reported step this fact belongs to. */
  readonly headline: string;
  /** A bounded single-line/paragraph excerpt, never a success or failure verdict. */
  readonly text: string;
  /** Only the timestamp the source actually carries, otherwise `null`. */
  readonly timestampMs: number | null;
  readonly timestampLabel: string | null;
}

const DEFAULT_EXCERPT_LIMIT = 160;

/** Collapse whitespace and cut on a word boundary at `limit` characters. */
export function boundExcerpt(text: string, limit: number = DEFAULT_EXCERPT_LIMIT): string {
  const normalized = text.replace(/\s+/g, " ").trim();
  if (normalized.length <= limit) {
    return normalized;
  }
  const slice = normalized.slice(0, limit + 1);
  const space = slice.lastIndexOf(" ");
  const cut =
    space >= Math.floor(limit * 0.6) ? slice.slice(0, space) : normalized.slice(0, limit);
  return `${cut.replace(/[\s,;:，。；：、.-]+$/u, "")}…`;
}

/**
 * The first readable prose paragraph of a Markdown value.
 *
 * Headings and code fences are structural, so a real paragraph leads when one
 * exists; a heading is used only when it is all the Harness wrote. Common
 * inline syntax is removed without interpreting the content.
 */
export function excerptMarkdown(
  markdown: string | null | undefined,
  limit: number = DEFAULT_EXCERPT_LIMIT,
): string | null {
  if (markdown == null || markdown.trim() === "") {
    return null;
  }
  const withoutComments = markdown.replace(/<!--[\s\S]*?-->/g, "");
  let firstHeading = "";
  let paragraph = "";
  let activeFence: string | null = null;

  for (const rawLine of withoutComments.split(/\r?\n/)) {
    const trimmed = rawLine.trim();
    const fence = /^(```+|~~~+)/.exec(trimmed);
    if (paragraph && (fence || isStructuralLine(trimmed) || /^(?:#{1,6} |[-*+] |\d+[.)] |\|)/.test(trimmed))) break;
    if (fence !== null) {
      const marker = fence[1][0];
      activeFence = activeFence === null ? marker : activeFence === marker ? null : activeFence;
      continue;
    }
    if (activeFence !== null || isStructuralLine(trimmed)) {
      continue;
    }

    const heading = /^(#{1,6})\s+(.*)$/.exec(trimmed);
    let content = heading === null ? trimmed : heading[2];
    content = content.replace(/^(?:>\s*)+/, "");
    content = content.replace(/^(?:[-*+]\s+|\d+[.)]\s+)/, "");
    if (content.startsWith("|") || content.endsWith("|")) {
      content = content.replace(/^\|/, "").replace(/\|$/, "").replace(/\s*\|\s*/g, " · ");
    }
    const text = stripInlineMarkdown(content);
    if (heading) {
      if (!firstHeading) firstHeading = text;
    } else if (text) {
      paragraph = paragraph ? `${paragraph} ${text}` : text;
      if (paragraph.length > limit) break;
    }
  }

  const excerpt = paragraph || firstHeading;
  return excerpt ? boundExcerpt(excerpt, limit) : null;
}

function isStructuralLine(line: string): boolean {
  return (
    line === "" ||
    /^([-*_=])\1{2,}$/.test(line) ||
    /^\|?[\s:|-]+\|?$/.test(line) ||
    /^<[^>]+>$/.test(line)
  );
}

function stripInlineMarkdown(line: string): string {
  return line
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/__([^_]+)__/g, "$1")
    .replace(/~~([^~]+)~~/g, "$1")
    .replace(/<\/?[^>]+>/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function stepStatusLabel(status: StepStatus): string {
  switch (status) {
    case "pending":
      return "等待执行";
    case "running":
      return "执行中";
    case "blocked":
      return "受阻";
    case "done":
      return "已结束";
    case "skipped":
      return "已跳过";
  }
}

function resultLeadFact(task: TaskRecord): TaskLeadFact | null {
  const markdown = task.resultMarkdown?.trim() ?? "";
  if (markdown === "") {
    return null;
  }
  return {
    source: "result",
    sourceLabel: "HARNESS RESULT",
    kind: "result",
    headline: "执行结果摘要",
    text: excerptMarkdown(markdown) ?? "Result 正文已同步；阅读完整结果查看内容。",
    timestampMs: task.resultRecordedAtMs,
    timestampLabel: task.resultRecordedAtMs === null ? null : "记录于",
  };
}

function cancelledLeadFact(task: TaskRecord): TaskLeadFact {
  const answer = task.cancelState === null ? null : CANCEL_STATE_LABELS[task.cancelState];
  const reason =
    task.cancelReason === null || task.cancelReason === ""
      ? null
      : displayCancelReason(task.cancelReason);
  return {
    source: "hub",
    sourceLabel: "HUB",
    kind: "cancel",
    headline: answer ?? TASK_STATUS_META.cancelled.label,
    text: reason ?? "未记录取消原因。",
    timestampMs: task.updatedAtMs,
    timestampLabel: "更新于",
  };
}

function dispatchedLeadFact(
  task: TaskRecord,
  progressSummary: ProgressSummary | null,
): TaskLeadFact {
  if (task.progress !== null && task.progress.length === 0) {
    return {
      source: "harness",
      sourceLabel: "HARNESS PROGRESS",
      kind: "progress",
      headline: "Harness Progress",
      text: "Harness 报告了空计划。",
      timestampMs: null,
      timestampLabel: null,
    };
  }

  const steps = task.progress;
  const step =
    steps?.find((candidate) => candidate.status === "running") ??
    steps?.find((candidate) => candidate.status === "blocked") ??
    steps?.find((candidate) => candidate.status === "pending") ??
    steps?.[steps.length - 1] ??
    null;
  if (step !== null) {
    const detail = step.detail?.trim() ?? "";
    const counts =
      progressSummary === null
        ? null
        : `已完成或跳过 ${formatProgressCounts(progressSummary)} 步`;
    const fallback =
      [counts, `状态：${stepStatusLabel(step.status)}`]
        .filter((part): part is string => part !== null && part !== "")
        .join(" · ") + "。";
    return {
      source: "harness",
      sourceLabel: "HARNESS PROGRESS",
      kind: "progress",
      headline: `Step ${step.index} · ${step.title}`,
      text: detail === "" ? fallback : boundExcerpt(detail),
      timestampMs: null,
      timestampLabel: null,
    };
  }

  const summary = task.harnessSummary?.trim() ?? "";
  if (summary !== "") {
    return {
      source: "harness",
      sourceLabel: "HARNESS SUMMARY",
      kind: "summary",
      headline: "Harness Summary",
      text: excerptMarkdown(summary) ?? "Harness 摘要已记录。",
      timestampMs: null,
      timestampLabel: null,
    };
  }

  return {
    source: "hub",
    sourceLabel: "HUB",
    kind: "status",
    headline: TASK_STATUS_META.dispatched.label,
    text:
      task.activityCount > 0
        ? `Harness 尚未报告 Progress 或 Result。已有 ${formatCount(task.activityCount)} 条 Activity。`
        : "Harness 尚未报告 Progress 或 Result。",
    timestampMs: task.updatedAtMs,
    timestampLabel: "更新于",
  };
}

function finishedWithoutResultLeadFact(task: TaskRecord): TaskLeadFact {
  const activity =
    task.activityCount > 0 ? `已有 ${formatCount(task.activityCount)} 条 Activity。` : null;
  return {
    source: "hub",
    sourceLabel: "HUB",
    kind: "status",
    headline: TASK_STATUS_META.finished.label,
    text: ["未记录 Result。", activity]
      .filter((part): part is string => part !== null)
      .join(" "),
    timestampMs: task.finishedAtMs ?? task.updatedAtMs,
    timestampLabel: task.finishedAtMs === null ? "更新于" : "结束于",
  };
}

function heldLeadFact(task: TaskRecord): TaskLeadFact {
  const blockedCount = task.blockedBy.length;
  return {
    source: "hub",
    sourceLabel: "HUB",
    kind: "status",
    headline: TASK_STATUS_META.held.label,
    text:
      blockedCount === 0
        ? "没有记录未完成的前置任务。"
        : `等待 ${formatCount(blockedCount)} 条前置任务尚未结束。`,
    timestampMs: task.updatedAtMs,
    timestampLabel: "更新于",
  };
}

function queuedLeadFact(task: TaskRecord): TaskLeadFact {
  const required = task.task.routing.requiredCapabilities ?? [];
  return {
    source: "hub",
    sourceLabel: "HUB",
    kind: "status",
    headline: TASK_STATUS_META.queued.label,
    text:
      required.length === 0
        ? "等待符合条件的 Worker 认领。"
        : `等待符合条件的 Worker 认领。要求能力：${required.join(" / ")}。`,
    timestampMs: task.updatedAtMs,
    timestampLabel: "更新于",
  };
}

/**
 * The one fact the Overview leads with.
 *
 * A cancellation answer stays first for a cancelled Task; otherwise a readable
 * Result wins, then the Harness's reported Progress or Summary for a dispatched
 * Task, then the honest Hub state. Timestamps come only from the source that
 * produced them.
 */
export function buildTaskLeadFact(
  task: TaskRecord,
  progressSummary: ProgressSummary | null,
): TaskLeadFact {
  if (task.status === "cancelled") {
    return cancelledLeadFact(task);
  }
  const result = resultLeadFact(task);
  if (result !== null) {
    return result;
  }
  if (task.status === "dispatched") {
    return dispatchedLeadFact(task, progressSummary);
  }
  if (task.status === "finished") {
    return finishedWithoutResultLeadFact(task);
  }
  if (task.status === "held") {
    return heldLeadFact(task);
  }
  return queuedLeadFact(task);
}
