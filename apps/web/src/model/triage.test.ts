// @vitest-environment node

import { expect, it } from "vitest";
import { emptyRoundStats, makeDeliverable, makeSnapshot, makeTaskRecord, makeWorker } from "../test/fixtures";
import { buildTaskRelationIndex } from "./taskRelations";
import { selectTaskPresentation } from "./taskPresentation";
import { cardFacts, classifyLink, inboxSemantic, linkRepoLabel, linkTitle, outputsOf, tokenCount } from "./triage";

it("derives Round step facts and downstream titles from one index", () => {
  const active = makeTaskRecord("active", {
    status: "running",
    task: { title: "Build" },
    rounds: emptyRoundStats({ current: 1, observed: 1, settled: 0, completedSteps: 1, knownSteps: 2, activeMs: 180_000 }),
  });
  const held = makeSnapshot("held", {
    status: "held",
    title: "Ship",
    dependencies: [{ taskId: "active", condition: "finished" as const }, { taskId: "done", condition: "finished" as const }],
    blockedBy: [{ taskId: "active", status: "running", condition: "finished" as const }],
  });
  const graph = buildTaskRelationIndex([active, held, makeSnapshot("done", { status: "finished" })]);
  const model = selectTaskPresentation(active, { graph, nowMs: 240000 });
  expect(model).toMatchObject({
    roundNumber: 1,
    activeTime: "3m",
    downstreamTasks: [{ title: "Ship" }],
  });
  expect(model.progress).toMatchObject({ kind: "steps", completedSteps: 1, knownSteps: 2 });
  expect(selectTaskPresentation(held, { graph }).blockers).toMatchObject([
    { title: "Build", rounds: { completedSteps: 1, knownSteps: 2 } },
  ]);
  expect(selectTaskPresentation({ ...active, status: "finished" }).roundNumber).toBe(1);
});
it("keeps assignment distinct from preferences and ignores offline inventory", () => {
  const workers = [
    makeWorker("first", { inventory: { capabilities: ["cpu"], slots: 1, executors: [] } }),
    makeWorker("second", { online: false, inventory: { capabilities: ["gpu"], slots: 1, executors: [] } }),
  ];
  const task = makeTaskRecord("q", {
    task: {
      prompt: "Check\n\n   output",
      routing: { requiredCapabilities: ["cpu", "gpu"], preferredWorkerId: "second" },
    },
  });
  expect(selectTaskPresentation(task, { workers })).toMatchObject({
    worker: { kind: "preferred" },
    promptExcerpt: "Check output",
    satisfiedCapabilities: ["cpu"],
    missingCapabilities: ["gpu"],
  });
  expect(selectTaskPresentation({ ...task, claimedWorkerId: "first" }, { workers }).worker.kind).toBe("assigned");
});
it("classifies standard code-host links, strips markup, and keeps missing usage absent", () => {
  const link = { id: "l", title: null, url: "https://github.com/org/repo/pull/42" };
  expect(classifyLink(link)).toMatchObject({ kind: "github_pr", shortLabel: "PR #42", fullLabel: "org/repo #42" });
  expect(classifyLink({ ...link, url: "https://github.com/org/repo/issues/2" })).toMatchObject({
    kind: "github_issue",
    shortLabel: "Issue #2",
  });
  expect(classifyLink({ ...link, url: "https://example.com/org/repo/wiki/42" })?.kind).toBe("external");
  expect(classifyLink({ ...link, url: "javascript:alert(1)" })).toBeNull();
  expect(classifyLink({ ...link, url: "javascript://git.example.com/org/repo/pull/42" })).toBeNull();
  expect(classifyLink({ ...link, url: "ftp://git.example.com/org/repo/pull/42" })).toBeNull();
  expect(classifyLink({ ...link, url: "https://gitlab.com/org/repo/-/merge_requests/7" })).toMatchObject({
    kind: "pull_request",
    shortLabel: "MR !7",
  });
  expect(classifyLink({ ...link, url: "https://github.com/org/repo/commit/abcdef1234567890" })?.kind).toBe("commit");
  const deliverable = makeDeliverable({
    result: { markdown: "# **Done** `now`\n\nDetails", recordedAtMs: 1, sha256: "a" },
  });
  expect(outputsOf(deliverable).resultExcerpt).toBe("Done now");
  expect(outputsOf(deliverable).resultPreview).toBe("Done now · Details");
  // A Task with no Result has no excerpt; there is no separate Summary fallback.
  expect(cardFacts(makeTaskRecord("test", { deliverable: { ...deliverable, result: null } })).resultExcerpt).toBe("");
  expect(tokenCount(null)).toBeNull();
});

it("classifies self-hosted GitHub Enterprise, GitLab, and Gitea repository paths", () => {
  const link = { id: "l", title: null, url: "" };
  const path = "org/repo/pull/63";
  const pr = classifyLink({ ...link, url: `https://git.example.com/${path}/files#review` })!;
  expect(pr).toMatchObject({
    kind: "pull_request", shortLabel: "PR #63", fullLabel: "git.example.com/org/repo #63",
    key: `git.example.com/${path}`,
  });
  expect(linkTitle(pr)).toBe("PR #63");
  expect(linkRepoLabel(pr)).toBe("git.example.com/org/repo");
  const mirror = classifyLink({ ...link, url: `https://mirror.example.com/${path}` })!;
  expect(mirror.key).toBe(`mirror.example.com/${path}`);
  expect(linkRepoLabel(mirror)).toBe("mirror.example.com/org/repo");
  const other = classifyLink({ ...link, url: `https://git.example.com:8443/${path}` })!;
  expect(other.key).not.toBe(pr.key);
  expect(linkRepoLabel(other)).not.toBe(linkRepoLabel(pr));
  expect(linkTitle(classifyLink({ ...link, url: `https://github.com/${path}/files`, title: "Patch" })!)).toBe("Patch");
  expect(classifyLink({ ...link, url: "https://example.org/commit/abcd1234" })?.kind).toBe("external");
  expect(linkTitle(classifyLink({ ...link, url: "https://example.org/help/pull/63/files" })!)).toBe("files");
  expect(classifyLink({ ...link, url: "https://codeberg.example/org/repo/pulls/9" })).toMatchObject({
    kind: "pull_request",
    shortLabel: "PR #9",
    fullLabel: "codeberg.example/org/repo #9",
  });
  expect(classifyLink({ ...link, url: "https://git.example.com/org/repo/issues/7" })).toMatchObject({
    kind: "issue",
    shortLabel: "Issue #7",
    fullLabel: "git.example.com/org/repo #7",
  });
  expect(classifyLink({ ...link, url: "https://gitlab.example.com/org/repo/-/merge_requests/5" })).toMatchObject({
    kind: "pull_request",
    shortLabel: "MR !5",
    fullLabel: "gitlab.example.com/org/repo !5",
  });
  expect(classifyLink({ ...link, url: "https://git.example.com/org/repo/commit/abcdef1234567890" })).toMatchObject({
    kind: "commit",
    shortLabel: "abcdef123456",
  });
});

it("uses registered links alone even when the report links another PR", () => {
  const base = "https://github.com/org/repo/pull/";
  const task = makeTaskRecord("links", { deliverable: makeDeliverable({
    result: { markdown: `[Review](${base}43)`, recordedAtMs: 1, sha256: "a" },
    links: [{ id: "one", url: `${base}42`, title: "Registered" }],
  }) });
  expect(cardFacts(task).links.map(link => link.shortLabel)).toEqual(["PR #42"]);
});

it("turns Markdown tables into readable card text while preserving issue numbers", () => {
  const markdown = "## Review\n\n| PR | Result |\n| :--- | ---: |\n| #433 | `Approved` |\n\n#417 still pending";
  const { resultPreview } = outputsOf(makeDeliverable({ result: { markdown, recordedAtMs: 1, sha256: "a" } }));
  expect(resultPreview).toContain("#433 · Approved");
  expect(resultPreview).toContain("#417 still pending");
  expect(resultPreview).not.toMatch(/---|\||`|##/);
});

it("only treats semantic inbox markers at the message prefix as status", () => {
  expect(inboxSemantic("[merged] shipped").semantic).toBe("merged");
  expect(inboxSemantic("Please inspect [failed] in the log").semantic).toBeNull();
  expect(inboxSemantic("```text\n[decision]\n```").semantic).toBeNull();
});

it("keeps GitLab subgroups in related MR and issue titles and repository labels", () => {
  const repo = "gitlab.com/company/group/project";
  for (const [suffix, title] of [["merge_requests/5/diffs", "MR !5"], ["issues/7", "Issue #7"]]) {
    const link = classifyLink({ id: "ref", title: null, url: `https://${repo}/-/${suffix}` })!;
    expect(linkTitle(link)).toBe(title);
    expect(linkRepoLabel(link)).toBe(repo);
  }
});

it("collapses whitespace before truncating card text and keeps full link titles", () => {
  const text = "a".repeat(318) + " \n  bc";
  const task = makeTaskRecord("preview");
  const facts = cardFacts({ ...task, task: { ...task.task, prompt: text }, cancelReason: text });
  expect(facts.promptExcerpt).toBe("a".repeat(318) + " b");
  expect(facts.cancelReason).toBe(facts.promptExcerpt);
  const link = classifyLink({ id: "doc", title: text, url: "https://example.com/file.pdf" });
  expect(link?.shortLabel).toBe("a".repeat(318) + " bc");
});

it("distinguishes missing token counts from zero and excludes reasoning tokens", () => {
  const usage = {
    inputTokens: null, outputTokens: null, cacheReadTokens: null, cacheWriteTokens: null, reasoningTokens: 10,
  };
  expect(tokenCount(usage)).toBeNull();
  expect(tokenCount({ ...usage, outputTokens: 0 })).toBe(0);
  expect(tokenCount({ ...usage, inputTokens: 1, outputTokens: 2, cacheReadTokens: 3, cacheWriteTokens: 4 })).toBe(10);
});
