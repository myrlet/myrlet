import type { Deliverable, LinkMetadata, ProgressStep, TaskRecord, TokenUsage } from "../api/types";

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

export function outputsOf(deliverable?: Deliverable) {
  const artifacts = deliverable?.artifacts ?? [];
  const isImage = (file: (typeof artifacts)[number]) => file.mediaType?.toLowerCase().startsWith("image/");
  const imageArtifacts = artifacts.filter(isImage);
  const first = deliverable?.result?.markdown
    .trim()
    .split(/\n\s*\n/, 1)[0]
    .replace(/!?(?:\[([^\]]*)\])\([^)]*\)/g, "$1")
    .replace(/^\s*#{1,6}\s*|[*`~]/gm, "")
    .trim();
  return {
    resultExcerpt: (first || deliverable?.summary || "").replace(/\s+/g, " ").trim().slice(0, 320),
    links: (deliverable?.links ?? []).map(classifyLink).filter((link) => link !== null),
    imageArtifacts,
    documentArtifacts: artifacts.filter((file) => !isImage(file)),
    totalArtifacts: artifacts.length,
    imageCount: imageArtifacts.length,
  };
}

export function tokenCount(usage?: TokenUsage | null) {
  if (!usage || (usage.inputTokens == null && usage.outputTokens == null && usage.reasoningTokens == null)) return null;
  return (usage.inputTokens ?? 0) + (usage.outputTokens ?? 0) + (usage.reasoningTokens ?? 0);
}

export function stepPace(step: ProgressStep, now: number) {
  const elapsedMin =
    step.startedAtMs == null ? null : Math.max(0, Math.floor(((step.endedAtMs ?? now) - step.startedAtMs) / 60000));
  return { elapsedMin, isOverrun: elapsedMin !== null && step.estimateMin != null && elapsedMin > step.estimateMin };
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
  const { links, resultExcerpt, imageCount, totalArtifacts } = outputsOf(record.deliverable);
  return {
    updatedAtMs: record.updatedAtMs,
    routing: record.task.routing,
    completionPolicy: record.task.execution?.completionPolicy,
    progress: record.progress,
    promptExcerpt: record.task.prompt.trim().replace(/\s+/g, " ").slice(0, 320),
    timeout: timeoutText(record.task.execution?.timeoutSeconds),
    tokens: tokenCount(record.run?.usage),
    startedAtMs: record.run?.startedAtMs,
    endedAtMs: record.run?.endedAtMs,
    links, resultExcerpt, imageCount, totalArtifacts,
  };
}
