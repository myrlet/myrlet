import type { Deliverable, LinkMetadata, ProgressStep, RoundDetail, SnapshotTaskSummary, TaskRecord, TokenUsage } from "../api/types";

/** Absolute HTTP(S) destination only; anything else is refused rather than linked. */
export function safeHttpUrl(url: string | null | undefined): string | null {
  if (url == null) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      return parsed.toString();
    }
    return null;
  } catch {
    return null;
  }
}

export type LinkKind =
  | "github_pr"
  | "github_issue"
  | "pull_request"
  | "issue"
  | "commit"
  | "document"
  | "file"
  | "external";

export interface ClassifiedLink extends LinkMetadata {
  readonly kind: LinkKind;
  readonly shortLabel: string;
  readonly fullLabel: string;
  /** Lowercase repository/path key (GitHub.com is the implicit host) for PR review correlation, when applicable. */
  readonly key: string | null;
}

const GENERIC_TITLES = /^(?:PR|MR|issue|commit|link|file|document)$/i;

// GitLab's explicit /-/ separator lets us keep nested project namespaces
// without treating arbitrary nested pages as repository links.
function repositoryMatch(path: string) {
  return path.match(/^\/([^/]+\/[^/]+(?:\/[^/]+)*)\/-\/(merge_requests|issues)\/(\d+)(?:\/|$)/)
    ?? path.match(/^\/([^/]+\/[^/]+)\/(?:-\/)?(pull|pulls|merge_requests|issues)\/(\d+)(?:\/|$)/);
}

function classifyParsed(url: URL): Pick<ClassifiedLink, "kind" | "shortLabel" | "fullLabel" | "key"> {
  const host = url.hostname.toLowerCase();
  const github = host === "github.com";
  const codeHost = github || host === "gitlab.com";
  const hostPrefix = github && !url.port ? "" : `${url.host}/`;
  const path = url.pathname;
  /* Recognize repository paths on arbitrary hosts (GitHub Enterprise, self-hosted
     GitLab, Gitea/Forgejo) so self-hosted links keep their semantic kind. */
  const match = repositoryMatch(path);
  if (match) {
    const [, repo, operation, number] = match;
    if (operation === "issues") {
      return {
        kind: github ? "github_issue" : "issue",
        shortLabel: `Issue #${number}`,
        fullLabel: `${hostPrefix}${repo} #${number}`,
        key: null,
      };
    }
    const merge = operation === "merge_requests";
    return {
      kind: github ? "github_pr" : "pull_request",
      shortLabel: merge ? `MR !${number}` : `PR #${number}`,
      fullLabel: merge ? `${hostPrefix}${repo} !${number}` : `${hostPrefix}${repo} #${number}`,
      key: `${hostPrefix}${repo}/${operation}/${number}`.toLowerCase(),
    };
  }
  const commit = path.match(/^\/[^/]+\/[^/]+\/(?:[^/]+\/)*commit\/([0-9a-f]{7,64})\/?$/i);
  if (commit) {
    const short = commit[1].slice(0, 12);
    return { kind: "commit", shortLabel: short, fullLabel: short, key: null };
  }
  if (/\.(?:md|pdf|docx?|odt)\/?$/i.test(path) || host === "docs.google.com") {
    const part = path.split("/").filter(Boolean).pop() ?? host;
    return { kind: "document", shortLabel: part, fullLabel: part, key: null };
  }
  if ((codeHost && /\/blob\/|\/releases\/download\//.test(path)) || /\.[a-z0-9]{1,8}$/i.test(path)) {
    const part = path.split("/").filter(Boolean).pop() ?? host;
    return { kind: "file", shortLabel: part, fullLabel: part, key: null };
  }
  const label = url.hostname;
  return { kind: "external", shortLabel: label, fullLabel: label, key: null };
}

/** Classify one HTTP(S) URL with optional supplied title; non-HTTP(S) is refused. */
export function classifyHref(
  raw: string,
  suppliedTitle?: string | null,
  id = "link",
  sourceRoundNumber?: number | null,
): ClassifiedLink | null {
  const href = safeHttpUrl(raw);
  if (href === null) return null;
  const url = new URL(href);
  const classified = classifyParsed(url);
  const clean = (suppliedTitle ?? "").trim().replace(/\s+/g, " ");
  let shortLabel = classified.shortLabel;
  let fullLabel = classified.fullLabel;
  if (clean && classified.kind !== "github_pr" && classified.kind !== "github_issue"
      && classified.kind !== "pull_request" && classified.kind !== "issue") {
    shortLabel = clean;
    fullLabel = clean;
  }
  return {
    id,
    title: suppliedTitle ?? null,
    url: href,
    sourceRoundNumber: sourceRoundNumber ?? undefined,
    kind: classified.kind,
    shortLabel,
    fullLabel,
    key: classified.key,
  };
}

export function classifyLink(link: LinkMetadata): ClassifiedLink | null {
  return classifyHref(link.url, link.title, link.id, link.sourceRoundNumber);
}

/** Stable human title for one classified link (used by related resources). */
export function linkTitle(link: ClassifiedLink): string {
  const clean = (link.title ?? "").trim().replace(/\s+/g, " ");
  if (clean && clean !== link.url && !GENERIC_TITLES.test(clean)) return clean;
  if (link.kind === "github_pr" || link.kind === "pull_request" ||
      link.kind === "github_issue" || link.kind === "issue") return link.shortLabel;
  const url = new URL(link.url);
  const part = url.pathname.split("/").filter(Boolean).pop();
  if (link.kind === "commit") return (part ?? url.hostname).slice(0, 12);
  return part || url.hostname;
}

/** Human kind label for one classified link. */
export function linkKindLabel(link: ClassifiedLink): string {
  switch (link.kind) {
    case "github_pr":
    case "pull_request":
      return new URL(link.url).pathname.includes("/merge_requests/") ? "Merge Request" : "Pull Request";
    case "github_issue":
    case "issue": return "Issue";
    case "commit": return "Commit";
    case "file": return "File";
    case "document": return "Document";
    case "external": return "Link";
  }
}

/** Repository display path for a recognized repository link, else the hostname. */
export function linkRepoLabel(link: ClassifiedLink): string {
  const url = new URL(link.url);
  const codeHost = /^(?:github\.com|gitlab\.com)$/i.test(url.hostname);
  const repoLink = link.kind === "github_pr" || link.kind === "github_issue"
    || link.kind === "pull_request" || link.kind === "issue" || link.kind === "commit";
  if (codeHost || repoLink) {
    const repo = repositoryMatch(url.pathname)?.[1] ?? url.pathname.split("/").filter(Boolean).slice(0, 2).join("/");
    if (repo) return url.host === "github.com" ? repo : `${url.host}/${repo}`;
  }
  return url.hostname;
}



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

function timeoutText(seconds?: number | null) {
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
    steps: steps.map(({ index, title, status, startedAtMs, endedAtMs, estimateMin, detail }) => {
      const note = detail?.trim();
      return {
        index,
        title: title.trim().slice(0, 160),
        status,
        estimateMin,
        ...(startedAtMs == null ? {} : { startedAtMs }),
        ...(endedAtMs == null ? {} : { endedAtMs }),
        ...(note ? { detail: note.length > 240 ? `${note.slice(0, 240)}…` : note } : {}),
      };
    }),
    weighted: weightedPlan(steps, round.knownSteps),
    updatedAtMs,
    number: round.number,
    startedAtMs: round.startedAtMs,
    settled: round.endedAtMs == null ? null : {
      endedAtMs: round.endedAtMs, reason: round.reason, usage: round.usage, result,
    },
    recent: done ? { title: done.title.trim().slice(0, 160), startedAtMs: done.startedAtMs, endedAtMs: done.endedAtMs } : null,
    timing: first ? {
      status: first.status,
      estimateMin: first.estimateMin,
      ...(first.startedAtMs == null ? {} : { startedAtMs: first.startedAtMs }),
    } : null,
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
  const preview = markdownParagraphs(clean).filter(Boolean).join(" · ")
    .replace(/\b([a-f0-9]{7})[a-f0-9]{33}\b/gi, "$1")
    .replace(/https?:\/\/github\.com\/[\w.-]+\/[\w.-]+\/(?:pull|issues)\/\d+\b(?:[/?#][\w./?=#&%-]*)?/gi,
      url => githubLabel(url) ?? url).replace(/\bPR\s+PR\s+#/gi, "PR #");
  return preview.length > 240 ? `${preview.slice(0, 239).trimEnd()}…` : preview;
}

type InboxSemantic = "merged" | "blocked" | "decision" | "failed" | null;
export function inboxSemantic(markdown: string) {
  const match = /^(\s*(?:@[^\s]+\s+)?)(?:\[(merged|blocked|decision|failed)\]\s*)/i.exec(markdown);
  const semantic = match?.[2].toLowerCase() as Exclude<InboxSemantic, null> | undefined;
  return {
    semantic: semantic ?? null,
    markdown: semantic && match ? `${match[1]}${markdown.slice(match[0].length)}` : markdown,
  };
}
