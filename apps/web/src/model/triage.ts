import type { Deliverable, LinkMetadata, RoundDetail, SnapshotTaskSummary, TaskRecord, TokenUsage } from "../api/types";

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

export type ClassifiedLink = NonNullable<ReturnType<typeof classifyLink>> & {
  /** A card shortcut from a reply, independent of registered Link provenance. */
  readonly mentionedInRound?: number;
};

export function linkSource(link: ClassifiedLink) {
  if (link.mentionedInRound != null) return `Mentioned in Round ${link.mentionedInRound} result`;
  if (link.sourceRoundNumber != null) return `Registered in Round ${link.sourceRoundNumber}`;
}

/** Only rendered GitHub anchors supplement registered outputs. Keep authored links first. */
export function outputLinks(registered: readonly ClassifiedLink[], urls: readonly string[]) {
  const links = [...registered];
  const key = (link: ClassifiedLink) => `${link.kind}:${link.fullLabel.toLowerCase()}`;
  const seen = new Set(registered.map(key));
  for (const url of urls) {
    const link = classifyLink({ id: url, url, title: null });
    if (!link || link.kind === "external" || seen.has(key(link))) continue;
    seen.add(key(link));
    links.push(link);
  }
  return links;
}

export function outputsOf(deliverable?: Deliverable) {
  const artifacts = deliverable?.artifacts ?? [];
  const isImage = (file: (typeof artifacts)[number]) => file.mediaType?.toLowerCase().startsWith("image/");
  const imageArtifacts = artifacts.filter(isImage);
  const links: ClassifiedLink[] = (deliverable?.links ?? []).map(classifyLink).filter((link) => link !== null);
  const paragraphs = deliverable?.result?.markdown
    .trim()
    .slice(0, 1024)
    .replace(/!?(?:\[([^\]]*)\])\([^)]*\)/g, "$1")
    .replace(/^\s*#{1,6}\s*|[*`~]/gm, "")
    .trim().split(/\n\s*\n/);
  return {
    resultExcerpt: (paragraphs?.[0] ?? "").replace(/\s+/g, " ").trim().slice(0, 320),
    resultPreview: (paragraphs?.join(" · ") ?? "").replace(/\s+/g, " ").trim().slice(0, 320),
    links,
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

export function cardRoundNumber(task: SnapshotTaskSummary | TaskRecord) {
  return task.status === "running" && task.rounds.knownSteps > 0 ? task.rounds.current : null;
}

/** Bounded text for zoomed cards. The full plan and Result stay in the reader. */
export function cardRound(round: RoundDetail, updatedAtMs: number) {
  const steps = [...(round.progress ?? [])].sort((a, b) => a.index - b.index);
  const active = steps.filter(step => step.status === "running" || step.status === "blocked");
  const first = active.find(step => step.status === "running") ?? active[0];
  return {
    updatedAtMs,
    number: round.number,
    completedSteps: round.completedSteps,
    knownSteps: round.knownSteps,
    focus: first ? `${first.status === "blocked" ? "Blocked · " : ""}${first.title.trim()}` : null,
    note: first?.detail?.trim().replace(/\s+/g, " ").slice(0, 240) || null,
    additional: Math.max(0, active.length - 1),
    // Never infer the current step from the completed count. Other unresolved
    // steps retain their own statuses and only a bounded title and estimate.
    remaining: steps.filter(step => step !== first && step.status !== "done" && step.status !== "skipped")
      .slice(0, 3).map(({ index, status, title, estimateMin }) => ({ index, status, title: title.trim().slice(0, 160), estimateMin })),
  };
}

export type CardRound = ReturnType<typeof cardRound>;
