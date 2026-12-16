import { expect, it } from "vitest";
import { emptyRoundStats, makeDeliverable, makeSnapshot, makeTaskRecord, makeWorker } from "../test/fixtures";
import { buildTaskRelationIndex } from "./taskRelations";
import { selectTaskPresentation } from "./taskPresentation";
import { cardFacts, classifyLink, outputLinks, outputsOf, tokenCount } from "./triage";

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
it("classifies links by actual hostname, strips markup, and keeps missing usage absent", () => {
  const link = { id: "l", title: null, url: "https://github.com/org/repo/pull/42" };
  expect(classifyLink(link)).toMatchObject({ kind: "github_pr", shortLabel: "PR #42", fullLabel: "org/repo #42" });
  expect(classifyLink({ ...link, url: "https://github.com/org/repo/issues/2" })).toMatchObject({
    kind: "github_issue",
    shortLabel: "Issue #2",
  });
  expect(classifyLink({ ...link, url: "https://fakegithub.com/org/repo/pull/42" })?.kind).toBe("external");
  expect(classifyLink({ ...link, url: "javascript:alert(1)" })).toBeNull();
  const deliverable = makeDeliverable({
    result: { markdown: "# **Done** `now`\n\nDetails", recordedAtMs: 1, sha256: "a" },
  });
  expect(outputsOf(deliverable).resultExcerpt).toBe("Done now");
  expect(outputsOf(deliverable).resultPreview).toBe("Done now · Details");
  // A Task with no Result has no excerpt; there is no separate Summary fallback.
  expect(cardFacts(makeTaskRecord("test", { deliverable: { ...deliverable, result: null } })).resultExcerpt).toBe("");
  expect(tokenCount(null)).toBeNull();
});

it("shows linked PRs once, excluding code, images, raw HTML and unreferenced definitions", async () => {
  const { resultLinks } = await import("./resultLinks");
  const base = "https://github.com/org/repo/pull/";
  const markdown = [
    `[Patch](${base}42#discussion) and ${base}43. See [review][pr].`,
    `\`${base}55\` ![image](${base}56)`,
    `~~~\n${base}57\n~~~`,
    `<a href="${base}58">example</a>`,
    `[pr]: ${base}44\n[unused]: ${base}59`,
  ].join("\n\n");
  const registered = outputsOf(makeDeliverable({ links: [
    { id: "one", url: `${base}42`, title: "Registered" },
    { id: "two", url: "https://github.com/org/repo/issues/43", title: null },
  ] })).links;
  const links = outputLinks(registered, resultLinks(markdown));
  expect(links.map(link => link.shortLabel)).toEqual(["PR #42", "Issue #43", "PR #43", "PR #44"]);
  expect(links[0].title).toBe("Registered");
});
