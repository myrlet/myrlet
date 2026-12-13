import { expect, it } from "vitest";
import { makeDeliverable, makeSnapshot, makeTaskRecord, makeWorker } from "../test/fixtures";
import { buildTaskRelationIndex } from "./taskRelations";
import { selectTaskPresentation } from "./taskPresentation";
import { cardFacts, classifyLink, outputsOf, tokenCount } from "./triage";

it("derives real upstream progress, active pace, and downstream titles from one index", () => {
  const active = makeTaskRecord("active", {
    status: "dispatched",
    task: { title: "Build" },
    progress: [
      { index: 1, status: "done", title: "Install", estimateMin: 1 },
      { index: 2, status: "running", title: "Build app", startedAtMs: 60000, estimateMin: 2 },
    ],
  });
  const held = makeSnapshot("held", {
    status: "held",
    title: "Ship",
    dependencies: ["active"],
    blockedBy: [{ taskId: "active", status: "dispatched" }],
  });
  const graph = buildTaskRelationIndex([active, held]);
  const model = selectTaskPresentation(active, { graph, nowMs: 240000 });
  expect(model).toMatchObject({
    elapsedMin: 3,
    isOverrun: true,
    activeStep: { index: 2 },
    downstreamTasks: [{ title: "Ship" }],
  });
  expect(selectTaskPresentation(held, { graph }).upstreamTasks).toMatchObject([
    { title: "Build", progressSummary: { resolvedSteps: 1, totalSteps: 2 } },
  ]);
  expect(selectTaskPresentation({ ...active, status: "finished" }).activeStep).toBeNull();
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
it("classifies links by actual hostname, strips markup, and preserves missing usage", () => {
  const link = { id: "l", title: null, url: "https://github.com/org/repo/pull/42" };
  expect(classifyLink(link)).toMatchObject({ kind: "github_pr", shortLabel: "PR #42", fullLabel: "org/repo #42" });
  expect(classifyLink({ ...link, url: "https://github.com/org/repo/issues/2" })).toMatchObject({
    kind: "github_issue",
    shortLabel: "Issue #2",
  });
  expect(classifyLink({ ...link, url: "https://fakegithub.com/org/repo/pull/42" })?.kind).toBe("external");
  expect(classifyLink({ ...link, url: "javascript:alert(1)" })).toBeNull();
  const deliverable = makeDeliverable({
    summary: "Fallback",
    result: { markdown: "# **Done** `now`\n\nDetails", recordedAtMs: 1, sha256: "a" },
  });
  expect(outputsOf(deliverable).resultExcerpt).toBe("Done now");
  expect(cardFacts(makeTaskRecord("test", { deliverable: { ...deliverable, result: null } })).resultExcerpt).toBe(
    "Fallback",
  );
  expect(tokenCount(null)).toBeNull();
});
