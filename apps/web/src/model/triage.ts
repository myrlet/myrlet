import type { Deliverable, LinkMetadata, ProgressStep, RoundDetail, SnapshotTaskSummary, TaskRecord, TokenUsage } from "../api/types";

export function classifyLink(link: LinkMetadata) {
  try {
    const url = new URL(link.url);
    if (!["https:", "http:"].includes(url.protocol)) return null;
    const match =
      url.hostname === "github.com" && url.pathname.match(/^\/([^/]+\/[^/]+)\/(pull|issues)\/(\d+)(?:\/|$)/);
    if (match) {
      const pr = match[2] === "pull";
      return {
        ...link,
        kind: pr ? "github_pr" : "github_issue",
        shortLabel: `${pr ? "PR" : "Issue"} #${match[3]}`,
        fullLabel: `${match[1]} #${match[3]}`,
      };
    }
    const label = link.title?.trim() || url.hostname;
    return { ...link, kind: "external", shortLabel: label, fullLabel: label };
  } catch {
    return null;
  }
}

export type ClassifiedLink = NonNullable<ReturnType<typeof classifyLink>>;

export function linkSource(link: ClassifiedLink) {
  if (link.sourceRoundNumber != null) return `Registered in Round ${link.sourceRoundNumber}`;
}

/** A bounded plain-text preview. Link targets stay in the Markdown reader. */
export function markdownParagraphs(markdown: string) {
  return markdown
    .trim()
    .slice(0, 1024)
    .replace(/!?(?:\[([^\]]*)\])\([^)]*\)/g, "$1")
    .replace(/^ {0,3}#{1,6}[ \t]+|[*`~]/gm, "")
    .replace(/^[ \t]*\|?[ \t]*:?-+:?[ \t]*(?:\|[ \t]*:?-+:?[ \t]*)+\|?[ \t]*$/gm, "")
    .replace(/^[ \t]*\||\|[ \t]*$/gm, "")
    .replace(/[ \t]*\|[ \t]*/g, " · ")
    .trim().split(/\n\s*\n/);
}

/** Cards and the Links section use only explicitly registered Deliverable Links. */
export function outputsOf(deliverable?: Deliverable) {
  const artifacts = deliverable?.artifacts ?? [];
  const isImage = (file: (typeof artifacts)[number]) => file.mediaType?.toLowerCase().startsWith("image/");
  const imageArtifacts = artifacts.filter(isImage);
  const paragraphs = deliverable?.result ? markdownParagraphs(deliverable.result.markdown) : null;
  return {
    resultExcerpt: (paragraphs?.[0] ?? "").replace(/\s+/g, " ").trim().slice(0, 320),
    resultPreview: (paragraphs?.join(" · ") ?? "").replace(/\s+/g, " ").trim().slice(0, 320),
    links: (deliverable?.links ?? []).map(classifyLink).filter((link) => link !== null),
    imageArtifacts,
    documentArtifacts: artifacts.filter((file) => !isImage(file)),
    totalArtifacts: artifacts.length,
    imageCount: imageArtifacts.length,
  };
}

export function tokenCount(usage?: TokenUsage | null) {
  if (
    !usage ||
    (usage.inputTokens == null &&
      usage.cacheReadTokens == null &&
      usage.cacheWriteTokens == null &&
      usage.outputTokens == null)
  ) {
    return null;
  }
  return (
    (usage.inputTokens ?? 0) +
    (usage.cacheReadTokens ?? 0) +
    (usage.cacheWriteTokens ?? 0) +
    (usage.outputTokens ?? 0)
  );
}

export function timeoutText(seconds?: number | null) {
  if (seconds == null) return null;
  return seconds % 3600 === 0 && seconds > 0
    ? `${seconds / 3600}h`
    : seconds % 60 === 0
      ? `${seconds / 60}m`
      : `${seconds}s`;
}

/** Keep summaries, not the full input, Markdown and execution metadata, in the canvas cache. */
export function cardFacts(record: TaskRecord) {
  const { links, resultExcerpt, resultPreview, imageCount, totalArtifacts } = outputsOf(record.deliverable);
  return {
    updatedAtMs: record.updatedAtMs,
    failed: record.run?.endOutcome === "failed",
    tags: record.task.tags,
    handle: record.task.handle ?? null,
    priority: record.task.priority,
    routing: record.task.routing,
    completionPolicy: record.task.execution?.completionPolicy,
    rounds: record.rounds,
    cancelReason: record.cancelReason?.trim().replace(/\s+/g, " ").slice(0, 320) || null,
    promptExcerpt: record.task.prompt.trim().replace(/\s+/g, " ").slice(0, 320),
    timeout: timeoutText(record.task.execution?.timeoutSeconds),
    firstArtifact: record.deliverable.artifacts[0]?.name ?? null,
    runModel: record.run?.model ?? null,
    startedAtMs: record.run?.startedAtMs,
    endedAtMs: record.run?.endedAtMs,
    links, resultExcerpt, resultPreview, imageCount, totalArtifacts,
  };
}

export function cardRoundNumber(task: SnapshotTaskSummary | TaskRecord, expanded = false) {
  const { current, observed, settled, knownSteps } = task.rounds;
  if (task.status === "running" && (knownSteps > 0 || expanded)) return current;
  if (expanded && task.status === "idle" && current === null && observed > 0 && observed === settled) return observed;
  return null;
}

/** Bounded text for zoomed cards. The full plan and Result stay in the reader. */
export function weightedPlan(steps: readonly ProgressStep[], known: number) {
  if (!known || steps.length !== known || steps.some(s => !Number.isSafeInteger(s.estimateMin) || s.estimateMin < 1)) return;
  let total = 0, complete = 0;
  const segments = steps.map(({ status, estimateMin, startedAtMs, endedAtMs }) => {
    total += estimateMin;
    if (status === "done" || status === "skipped") complete += estimateMin;
    return { status, estimateMin, startedAtMs, endedAtMs };
  });
  return { segments, ratio: complete / total };
}

export function cardRound(round: RoundDetail, updatedAtMs: number) {
  const steps = [...(round.progress ?? [])].sort((a, b) => a.index - b.index);
  const active = round.endedAtMs === null ? steps.filter(step => step.status === "running" || step.status === "blocked") : [];
  const first = active.find(step => step.status === "running") ?? active[0];
  const done = steps.reduce<ProgressStep | undefined>((latest, step) =>
    step.status === "done" && step.endedAtMs != null && step.endedAtMs > (latest?.endedAtMs ?? -1)
      ? step : latest, undefined);
  const result = round.endedAtMs != null && round.result
    ? markdownParagraphs(round.result).join(" · ").replace(/\s+/g, " ").trim().slice(0, 320) : null;
  return {
    steps: steps.map(({ index, title, status, startedAtMs, endedAtMs, estimateMin }) =>
      ({ index, title: title.trim().slice(0, 160), status, startedAtMs, endedAtMs, estimateMin })),
    weighted: weightedPlan(steps, round.knownSteps),
    updatedAtMs,
    number: round.number,
    startedAtMs: round.startedAtMs,
    settled: round.endedAtMs == null ? null : {
      endedAtMs: round.endedAtMs, reason: round.reason, usage: round.usage, result,
    },
    recent: done ? { title: done.title.trim().slice(0, 160), startedAtMs: done.startedAtMs, endedAtMs: done.endedAtMs } : null,
    timing: first ? { status: first.status, estimateMin: first.estimateMin, startedAtMs: first.startedAtMs } : null,
    completedSteps: round.completedSteps,
    knownSteps: round.knownSteps,
    focus: first ? `${first.status === "blocked" ? "Blocked · " : ""}${first.title.trim()}` : null,
    note: first?.detail?.trim().replace(/\s+/g, " ").slice(0, 240) || null,
    additional: Math.max(0, active.length - 1),
    // Never infer the current step from the completed count. Other unresolved
    // steps retain their own statuses and only a bounded title and estimate.
    remaining: round.endedAtMs !== null ? [] : steps.filter(step => step !== first && step.status !== "done" && step.status !== "skipped")
      .slice(0, 3).map(({ index, status, title, estimateMin }) => ({ index, status, title: title.trim().slice(0, 160), estimateMin })),
  };
}

export type CardRound = ReturnType<typeof cardRound>;

/** Compact only bare GitHub URLs. Preserve authored link text and the exact destination. */
export function githubLabel(href: string) {
  const match = /^https?:\/\/github\.com\/[\w.-]+\/[\w.-]+\/(pull|issues)\/(\d+)(?=[/?#]|$)/i.exec(href);
  if (!match) return;
  if (match[1].toLowerCase() === "issues") return `Issue #${match[2]}`;
  const review = /#(?:pullrequestreview-|discussion_r)|\/reviews\//i.test(href);
  return `PR #${match[2]}${review ? " · review" : ""}`;
}

export function compactInboxPreview(markdown: string) {
  const clean = inboxSemantic(markdown).markdown;
  const [heading, body] = markdownParagraphs(clean);
  return [heading, body].filter(Boolean).join(" · ")
    .replace(/\b([a-f0-9]{7})[a-f0-9]{33}\b/gi, "$1")
    .replace(/https?:\/\/github\.com\/[\w.-]+\/[\w.-]+\/(?:pull|issues)\/\d+\b(?:[/?#][\w./?=#&%-]*)?/gi,
      url => githubLabel(url) ?? url).replace(/\bPR\s+PR\s+#/gi, "PR #").slice(0, 240);
}

export type InboxSemantic = "merged" | "blocked" | "decision" | "failed" | null;
export function inboxSemantic(markdown: string) {
  const match = /^\s*\[([a-z-]+)\]\s*/i.exec(markdown);
  const raw = match?.[1].toLowerCase();
  const semantic: InboxSemantic = raw === "merged" || raw === "blocked" || raw === "decision" || raw === "failed" ? raw : null;
  return { semantic, markdown: semantic ? markdown.slice(match![0].length) : markdown };
}
