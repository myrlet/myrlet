import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../../api/types";
import { formatDuration } from "../../format";

import { makeSnapshot, makeWorker, makeTaskRecord, makeDeliverable, emptyRoundStats } from "../../test/fixtures";
import type { RoundStats } from "../../api/types";
import { cardRound, weightedPlan } from "../../model/triage";
import { buildTaskRelationIndex } from "../../model/taskRelations";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { TaskCard } from "../TaskCard";
import { densityFor } from "./atlasViewport";
import { AtlasTaskNode } from "./AtlasTaskNode";

afterEach(cleanup);

const NOOP = (): void => undefined;
const emptyPlan = { steps: [], weighted: undefined, timing: null, recent: null, settled: null, startedAtMs: 1 };
const CREATED_MS = 1_700_000_000_000;

/** Derived Round statistics with a reported step count. */
function rounds(completedSteps: number, knownSteps: number): RoundStats {
  return emptyRoundStats({ current: null, observed: 1, settled: 1, completedSteps, knownSteps });
}

function cardElement(task: SnapshotTaskSummary, selected: boolean) {
  return (
    <AtlasTaskNode
      task={task}
      x={0}
      y={0}
      selected={selected}
      hovered={false}
      dragging={false}
      dimmed={false}
      density="regular"
      worker={undefined}
      onHover={NOOP}
      onSelect={NOOP}
    />
  );
}

function renderCard(task: SnapshotTaskSummary, selected = false) {
  return render(cardElement(task, selected));
}

function textOf(container: HTMLElement, selector: string): string {
  return container.querySelector(selector)?.textContent ?? "";
}

function statusName(container: HTMLElement): string {
  return textOf(container, ".triage-head .task-card-status");
}

function visibleFacts(container: HTMLElement): readonly string[] {
  return [
    statusName(container),
    textOf(container, ".triage-title"),
    textOf(container, container.querySelector('[data-status="finished"]') ? ".triage-footer > .truncate" : ".triage-body"),
  ];
}

describe("Atlas Task card information allocation", () => {
  it.each(["finished", "idle"] as const)("explains a held task's %s condition without displacing the title", condition => {
    const task = makeSnapshot("held", { status: "held", title: "Verify changes", priority: "high",
      blockedBy: [{ taskId: "build", condition, status: "running" }] });
    const view = renderCard(task);
    expect(textOf(view.container, ".triage-title")).toBe("Verify changes");
    expect(textOf(view.container, ".triage-head")).toContain("High");
    expect(textOf(view.container, ".triage-blockers")).toContain(condition === "finished"
      ? "Waiting for completion" : "Waiting for idle or completion");
  });

  it("summarizes a shared condition once and labels the visible subset of blockers", () => {
    const task = makeSnapshot("held", { status: "held", blockedBy: ["one", "two", "three"].map(taskId =>
      ({ taskId, condition: "finished" as const, status: "running" as const })) });
    const view = renderCard(task);
    const body = textOf(view.container, ".triage-blockers");
    expect(body).toContain("Waiting for completion");
    expect(body).toContain("2 of 3 shown");
    expect(body).not.toContain("Finish");
    expect(body.match(/Running/g)).toHaveLength(2);
  });

  it("keeps each requirement next to its blocker when conditions differ", () => {
    const view = renderCard(makeSnapshot("held", { status: "held", blockedBy: [
      { taskId: "one", condition: "finished", status: "running" },
      { taskId: "two", condition: "idle", status: "queued" },
    ] }));
    expect(Array.from(view.container.querySelectorAll(".triage-blockers .triage-condition"), row => row.textContent))
      .toEqual(["Finish", "Idle round or finish"]);
  });

  it("keeps priority visible on held Tasks without repeating the routing capability", () => {
    const task = makeTaskRecord("held", { status: "held", task: {
      handle: "dev-438", priority: "high", routing: { requiredCapabilities: ["engineering"] },
    } });
    const view = render(<TaskCard presentation={selectTaskPresentation(task)} />);
    expect(textOf(view.container, ".task-priority")).toBe("↑ High");
    expect(textOf(view.container, ".triage-footer")).toContain("@dev-438");
    expect(textOf(view.container, ".triage-footer")).not.toContain("engineering");
  });

  it("reads priority from the snapshot and stays quiet for normal or older Hubs", () => {
    const view = renderCard(makeSnapshot("pending", { priority: "low" }));
    expect(textOf(view.container, ".task-priority")).toBe("↓ Low");
    expect(view.container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("low priority");
    for (const priority of ["normal", undefined] as const) {
      view.rerender(cardElement(makeSnapshot("pending", { priority }), false));
      expect(view.container.querySelector(".task-priority")).toBeNull();
    }
  });

  it("distinguishes a worker from its harness and the model reported by the run", () => {
    const card = (model: string | null, name: string, executorKind: "codex" | "claude" = "codex") => {
      const task = makeTaskRecord("identity", { status: "running", claimedWorkerId: "machine", executorKind,
        run: { executorKind, model, startedAtMs: 1, endedAtMs: null, sessionId: null } });
      return <TaskCard presentation={selectTaskPresentation(task, { workers: [makeWorker("machine", { name })] })} />;
    };
    const view = render(card("gateway/deepseek-v3", "Build A"));
    const identity = () => view.container.querySelector<HTMLElement>(".worker-mark")?.dataset;
    const color = identity()?.ink;
    expect(color).toBeDefined();
    expect(identity()?.initials).toBe("BA");
    expect(view.container.querySelector('.card-runtime[data-harness="codex"]:not([data-same-vendor])')).toBeTruthy();
    expect(view.container.querySelector('.card-runtime .triage-executor [data-kind="codex"]')).toBeTruthy();
    expect(view.container.querySelector('.card-runtime .model-glyph[data-family="deepseek"]')).toBeTruthy();
    expect(view.container.querySelector('.card-runtime-dock')).toBeTruthy();
    expect(view.container.querySelector('.card-runtime-reveal [data-kind="codex"]')).toBeTruthy();
    expect(view.container.querySelector('.card-runtime .worker-mark')).toBeNull();
    // Same-vendor Codex + OpenAI collapses into a single brand icon while keeping both in aria-label.
    view.rerender(card("gpt-5", "Renamed", "codex"));
    expect(identity()?.ink).toBe(color);
    expect(identity()?.initials).toBe("RE");
    expect(view.container.querySelector('.card-runtime[data-harness="codex"][data-same-vendor="true"]')).toBeTruthy();
    expect(view.container.querySelector('.card-runtime .model-glyph')).toBeNull();
    expect(view.container.querySelector('.card-runtime-reveal')).toBeNull();
    expect(view.container.querySelector('.card-runtime-dock')).toBeNull();
    expect(view.container.querySelector('.card-runtime .triage-executor')?.getAttribute("aria-label")).toContain("gpt-5");
    // Same-vendor Claude Code + Claude also collapses.
    view.rerender(card("claude-sonnet-4", "Renamed", "claude"));
    expect(view.container.querySelector('.card-runtime[data-harness="claude"][data-same-vendor="true"]')).toBeTruthy();
    expect(view.container.querySelector('.card-runtime .model-glyph')).toBeNull();
    expect(view.container.querySelector('.card-runtime-reveal')).toBeNull();
    // Unrecognized model family stays cross-vendor with fallback glyph and visible Harness.
    view.rerender(card("custom/model", "Renamed", "codex"));
    expect(view.container.querySelector(".model-glyph[data-family]")).toBeNull();
    expect(view.container.querySelector(".model-glyph")?.getAttribute("title")).toContain("custom/model");
    expect(view.container.querySelector(".card-runtime .triage-executor")).toBeTruthy();
    view.rerender(card(null, "Renamed", "codex"));
    expect(view.container.querySelector(".model-glyph")).toBeNull();
    expect(view.container.querySelector(".card-runtime-dock, .card-runtime-reveal")).toBeNull();
    expect(view.container.querySelector(".card-runtime .triage-executor")).toBeTruthy();
  });

  it("uses a single current step only for fresh, connected, online compact runs", () => {
    const task = makeSnapshot("run", { status: "running", workerOnline: true, claimedWorkerId: "w", handle: "live",
      rounds: emptyRoundStats({ current: 2, observed: 2, knownSteps: 3 }) });
    const plan = { ...emptyPlan, number: 2, updatedAtMs: task.updatedAtMs, completedSteps: 0, knownSteps: 3,
      focus: "Check build", note: null, additional: 0, remaining: [] };
    const card = (snapshot = task, connected = true, online = true) => <TaskCard compactRun
      presentation={selectTaskPresentation(snapshot, { connected, workers: [makeWorker("w", { online })],
        roundsById: new Map([[task.id, plan]]) })} />;
    const view = render(card());
    expect(view.getByText("Check build")).toBeTruthy();
    for (const stale of [card(task, false), card(task, true, false), card({ ...task, workerOnline: false }),
      card({ ...task, updatedAtMs: task.updatedAtMs + 1 }), card({ ...task, rounds: emptyRoundStats({ current: 3 }) })]) {
      view.rerender(stale);
      expect(view.queryByText("Check build")).toBeNull();
      expect(view.getByText("@live")).toBeTruthy();
    }
  });

  it("keeps the Worker, Harness and live Round separate from cumulative counts in Fit", () => {
    const task = makeSnapshot("multi", {
      status: "running", claimedWorkerId: "w", executorKind: "codex", workerOnline: true,
      rounds: emptyRoundStats({ current: 3, observed: 3, settled: 2, completedSteps: 11, knownSteps: 13 }),
    });
    const plan = { ...emptyPlan, number: 3, updatedAtMs: task.updatedAtMs, completedSteps: 2, knownSteps: 4, focus: "Check build", note: "Run final tests", additional: 0, remaining: [] };
    const context = { workers: [makeWorker("w", { name: "local" })], roundsById: new Map([[task.id, plan]]) };
    const card = (snapshot: SnapshotTaskSummary) => (
      <TaskCard summaryOnly presentation={selectTaskPresentation(snapshot, context)} />
    );
    const view = render(card(task));
    expect(textOf(view.container, ".triage-owner")).toBe("local");
    expect(textOf(view.container, ".triage-executor")).toBe("Codex");
    expect(textOf(view.container, ".triage-focus")).toBe("Check build");
    expect(textOf(view.container, ".triage-line")).toContain("2/4 steps");
    expect(view.getByRole("progressbar", { name: "Round 3 steps" }).getAttribute("aria-valuemax")).toBe("4");
    view.rerender(card({ ...task, updatedAtMs: task.updatedAtMs + 1 }));
    expect(view.container.textContent).not.toContain("Check build");
    expect(view.container.textContent).toContain("11/13 total");
    view.rerender(card({ ...task, rounds: emptyRoundStats({ current: 4, observed: 4 }) }));
    expect(view.container.textContent).toContain("Round 4 · running");
    expect(view.queryByRole("progressbar")).toBeNull();
  });

  it.each(["running", "idle", "finished"] as const)("shows nine rounds and compact usage once on a %s card", status => {
    const usage = { inputTokens: 1_402_007, outputTokens: 347_020, reasoningTokens: null, cacheReadTokens: 174_240_512, cacheWriteTokens: 0 };
    const task = makeSnapshot("usage", { status, rounds: emptyRoundStats({
      observed: 9, settled: status === "running" ? 8 : 9, current: status === "running" ? 9 : null,
      activeMs: 90_000, completedSteps: 36, knownSteps: 36, usage,
    }) });
    const view = renderCard(task);
    if (status === "finished") {
      expect(view.container.querySelector(".triage-metrics")).toBeNull();
      expect(view.container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("9 rounds");
    } else {
      if (status === "running") {
        expect(view.container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("Round 9");
        expect(view.container.querySelector(".triage-metrics")).toBeNull();
        expect(view.container.querySelector(".triage-rounds")).toBeNull();
      } else expect(textOf(view.container, ".triage-rounds")).toBe("9 rounds");
      if (status === "idle") expect(view.getByText("176M · 99%").parentElement?.title).toContain("175,989,539 reported tokens");
    }
    expect(view.container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("175,989,539 reported tokens");
    const card = (zoom: number) => <TaskCard presentation={selectTaskPresentation(task)} density={densityFor(zoom)} summaryOnly />;
    for (const zoom of [1, 1.15, 1.5]) {
      view.rerender(card(zoom));
      expect(view.container.querySelectorAll(".triage-rounds, .card-round-number")).toHaveLength(1);
      expect(view.getAllByText("176M · 99%")).toHaveLength(1);
    }
    view.rerender(card(.45));
    expect(view.queryByText("176M · 99%")).toBeNull();
  });

  it("distinguishes a measured zero from unreported usage and includes cache totals", () => {
    const card = (inputTokens: number | null, cacheReadTokens: number | null = 500_000) => cardElement(makeSnapshot("cache", {
      status: "idle", rounds: emptyRoundStats({ usage: {
        inputTokens, outputTokens: null, reasoningTokens: null, cacheReadTokens, cacheWriteTokens: null,
      } }),
    }), false);
    const view = render(card(null, null));
    expect(view.container.querySelector(".triage-metrics")).toBeNull();
    view.rerender(card(0, null));
    expect(view.getByText("0 tok")).toBeTruthy();
    view.rerender(card(654_578, 500_000));
    expect(view.getByText("1.2M · 43%")).toBeTruthy();
  });

  it("adds real metrics and a step note as a live card gains room, and removes them at overview density", () => {
    const task = makeSnapshot("run", {
      status: "running", workerOnline: true, activityCount: 1228,
      rounds: emptyRoundStats({ observed: 3, current: 3, activeMs: 120000, knownSteps: 13, completedSteps: 11 }),
    });
    const plan = { ...emptyPlan, number: 3, updatedAtMs: task.updatedAtMs, completedSteps: 2, knownSteps: 4,
      focus: "Verify", note: "Run the targeted checks", additional: 0,
      remaining: [{ index: 4, title: "Publish report", status: "pending" as const, estimateMin: 8 }] };
    const presentation = selectTaskPresentation(task, { roundsById: new Map([[task.id, plan]]) });
    const card = (density: "compact" | "regular" | "detail" | "expanded") =>
      <TaskCard density={density} presentation={presentation} />;
    // The By Worker live card uses `detail`; Topology uses `regular` through 115%.
    const view = render(<TaskCard density={densityFor(1)} presentation={presentation} />);
    expect(view.container.querySelector(".triage-metrics")).toBeNull();
    view.rerender(card("detail"));
    expect(textOf(view.container, ".triage-metrics")).toContain("1,228 events");
    expect(textOf(view.container, ".triage-metrics")).toContain("2m");
    expect(view.queryByText(plan.note)).toBeNull();
    expect(textOf(view.container, ".triage-metrics")).toContain("11/13 total");
    view.rerender(<TaskCard density={densityFor(1.2)} presentation={presentation} />);
    expect(view.getByText(plan.note)).toBeTruthy();
    expect(view.getByTitle("Pending · Publish report").textContent).toContain("Est. 8m");
    expect(textOf(view.container, ".triage-line")).toContain("2/4 steps");
    view.rerender(card("regular"));
    expect(view.queryByText("Publish report")).toBeNull();
    expect(view.queryByText(plan.note)).toBeNull();
    expect(textOf(view.container, ".triage-focus")).toBe("Verify");
  });

  it("uses tile height for unresolved steps without repeating the current step", () => {
    const task = makeSnapshot("run", { status: "running", workerOnline: true,
      rounds: emptyRoundStats({ observed: 1, current: 1, knownSteps: 4 }) });
    const plan = { ...emptyPlan, number: 1, updatedAtMs: task.updatedAtMs, completedSteps: 0, knownSteps: 4,
      focus: "Review", note: "Read the report", additional: 0,
      remaining: [2, 3, 4].map(index => ({ index, title: `Check ${index}`, status: "pending" as const, estimateMin: 8 })) };
    const model = selectTaskPresentation(task, { roundsById: new Map([[task.id, plan]]) });
    const view = render(<TaskCard presentation={model} density="expanded" tileSize="large" />);
    expect(view.getAllByText("Review")).toHaveLength(1);
    expect(view.container.querySelectorAll(".triage-step-preview")).toHaveLength(3);
    view.rerender(<TaskCard presentation={model} density="expanded" tileSize="medium" />);
    expect(view.container.querySelectorAll(".triage-step-preview")).toHaveLength(1);
    expect(view.getByText(plan.note)).toBeTruthy();
  });

  it("shows the registered outputs once and keeps a PR mentioned only in prose out of the links", () => {
    const task = makeTaskRecord("review", { status: "idle", deliverable: makeDeliverable({
      result: { markdown: "Verified https://github.com/example/demo/pull/323", recordedAtMs: 9, sha256: "abc" },
      links: [{ id: "pr", url: "https://github.com/example/demo/pull/42", title: null }],
      artifacts: [{ id: "file", name: "notes.md", sha256: "abc", mediaType: "text/markdown", sizeBytes: 9 }],
    }) });
    const view = render(<TaskCard presentation={selectTaskPresentation(task)} density="expanded" tileSize="large" />);
    expect(view.getByText(/Verified/)).toBeTruthy();
    expect(view.getByText("notes.md")).toBeTruthy();
    expect(view.getAllByRole("link")).toHaveLength(1);
    expect(view.getByRole("link").getAttribute("href")).toBe("https://github.com/example/demo/pull/42");
  });

  it("keeps the model in the runtime pair and replaces prompt filler with the current round time", () => {
    const task = makeTaskRecord("quiet", { status: "running", workerOnline: true, executorKind: "codex",
      task: { prompt: "Original instructions" }, rounds: emptyRoundStats({ current: 1, observed: 1 }),
      run: { executorKind: "codex", model: "gpt-5", startedAtMs: 1, endedAtMs: null, sessionId: null } });
    const round = cardRound({ taskId: task.id, number: 1, startedAtMs: 1000, endedAtMs: null, reason: null,
      requestId: null, usage: null, knownSteps: 0, completedSteps: 0, hasResult: false, result: null, progress: null }, task.updatedAtMs);
    const presentation = selectTaskPresentation(task, { nowMs: 121000, roundsById: new Map([[task.id, round]]) });
    const view = render(<TaskCard presentation={presentation} density="expanded" tileSize="large" />);
    expect(view.container.querySelector(".card-runtime .triage-executor")?.getAttribute("aria-label")).toContain("gpt-5");
    expect(textOf(view.container, ".triage-footer")).not.toContain("gpt-5");
    expect(view.container.textContent).not.toContain("Original instructions");
    expect(view.container.textContent).toContain("This round · 2m");
  });

  it("keeps a settled reply separate from the Task Result and never converts prose into PR links", () => {
    const task = makeTaskRecord("idle", { status: "idle", workerOnline: true, controlAvailable: true,
      rounds: emptyRoundStats({ current: null, observed: 6, settled: 6 }),
      deliverable: makeDeliverable({ result: { markdown: "Task report", sha256: "abc", recordedAtMs: 10 } }) });
    const round = cardRound({ taskId: task.id, number: 6, startedAtMs: 1000, endedAtMs: 65000, reason: "interrupted",
      requestId: null, usage: null, knownSteps: 0, completedSteps: 0, hasResult: true, progress: null,
      result: "Round reply https://github.com/example/demo/pull/323" }, task.updatedAtMs);
    const presentation = selectTaskPresentation(task, { roundsById: new Map([[task.id, round]]) });
    const view = render(<TaskCard presentation={presentation} density="expanded" tileSize="large" />);
    expect(textOf(view.container, ".card-round-summary")).toContain("Round reply");
    expect(view.getByText("Interrupted")).toBeTruthy();
    expect(view.getByText("1m 4s")).toBeTruthy();
    expect(view.getByText("Task report")).toBeTruthy();
    expect(view.queryByRole("link")).toBeNull();
    view.rerender(<TaskCard presentation={presentation} density="regular" />);
    expect(view.container.textContent).not.toContain("Round reply");
  });

  it("attributes the blocker step to its actual Worker and discards it when the upstream version changes", () => {
    const source = makeSnapshot("source", { title: "Scan dependencies", status: "running", claimedWorkerId: "w",
      workerOnline: true, rounds: emptyRoundStats({ current: 1, observed: 1, knownSteps: 3 }) });
    const held = makeSnapshot("held", { status: "held", blockedBy: [{ taskId: source.id, condition: "finished", status: "running" }] });
    const round = cardRound({ taskId: source.id, number: 1, startedAtMs: 1000, endedAtMs: null, reason: null,
      requestId: null, usage: null, knownSteps: 3, completedSteps: 1, hasResult: false, result: null,
      progress: [{ index: 2, title: "Read lockfile", status: "running", startedAtMs: 5000, estimateMin: 1 }] }, source.updatedAtMs);
    const card = (updatedAtMs: number) => <TaskCard density="expanded" tileSize="large" presentation={selectTaskPresentation(held, {
      nowMs: 125000, workers: [makeWorker("w", { name: "Build Mac" })], roundsById: new Map([[source.id, round]]),
      graph: buildTaskRelationIndex([held, { ...source, updatedAtMs }]),
    })} />;
    const view = render(card(source.updatedAtMs));
    expect(textOf(view.container, ".card-prerequisite")).toContain("Build Mac");
    expect(view.getByText("Read lockfile")).toBeTruthy();
    expect(view.getByRole("progressbar", { name: "Prerequisite steps this round" }).getAttribute("aria-valuenow")).toBe("1");
    expect(view.container.querySelector(".card-step-time")?.getAttribute("data-overrun")).toBe("true");
    view.rerender(card(source.updatedAtMs + 1));
    expect(view.queryByText("Read lockfile")).toBeNull();
  });

  it("uses the most recent reported finish, not step index, and omits untimed or skipped work", () => {
    const task = makeSnapshot("run", { status: "running", workerOnline: true,
      rounds: emptyRoundStats({ current: 1, observed: 1, completedSteps: 4, knownSteps: 5 }) });
    const plan = cardRound({ number: 1, taskId: task.id, startedAtMs: 1, endedAtMs: null, reason: null,
      usage: null, requestId: null, result: null, hasResult: false, knownSteps: 5, completedSteps: 4,
      progress: [
        { index: 1, status: "done", title: "Verified", estimateMin: 1, startedAtMs: 2000, endedAtMs: 9000 },
        { index: 2, status: "done", title: "Older", estimateMin: 1, endedAtMs: 3000 },
        { index: 3, status: "done", title: "No time", estimateMin: 1 },
        { index: 4, status: "skipped", title: "Skipped", estimateMin: 1, endedAtMs: 12000 },
        { index: 5, status: "running", title: "Build", estimateMin: 1 },
      ] }, task.updatedAtMs);
    const model = selectTaskPresentation(task, { roundsById: new Map([[task.id, plan]]) });
    const view = render(<TaskCard presentation={model} density="expanded" tileSize="large" />);
    expect(view.getByTitle("Done · Verified").textContent).toContain("7s");
    expect(textOf(view.container, ".card-step-time")).not.toContain("Elapsed");
    expect(view.queryByText("Skipped")).toBeNull();
  });

  it("keeps previous steps distinct when a new Round has not reported its own plan", () => {
    const task = makeSnapshot("four", {
      status: "running", workerOnline: true,
      rounds: emptyRoundStats({ current: 4, observed: 4, settled: 3, knownSteps: 13, completedSteps: 13 }),
    });
    const plan = { ...emptyPlan, number: 4, updatedAtMs: task.updatedAtMs, completedSteps: 0, knownSteps: 0,
      focus: null, note: null, additional: 0, remaining: [] };
    const model = selectTaskPresentation(task, { roundsById: new Map([[task.id, plan]]) });
    const view = render(<TaskCard presentation={model} density="expanded" />);
    expect(textOf(view.container, ".triage-line")).toContain("Round 4 · running");
    expect(textOf(view.container, ".triage-metrics")).toContain("13/13 total");
    expect(view.queryByRole("progressbar")).toBeNull();
  });

  it("surfaces the registered file and deeper result text at reading zoom", () => {
    const task = makeTaskRecord("ship", { status: "finished", createdAtMs: 1, finishedAtMs: 120001,
      rounds: emptyRoundStats({ activeMs: 120000, observed: 1 }), deliverable: makeDeliverable({
      result: { markdown: "# Report\n\nVerified outputs", recordedAtMs: 7, sha256: "abc" },
      artifacts: [{ id: "1", name: "report.md", sha256: "abc", mediaType: "text/markdown", sizeBytes: 9 }],
    }) });
    const view = render(<TaskCard density="expanded" presentation={selectTaskPresentation(task)} />);
    expect(textOf(view.container, ".triage-excerpt")).toContain("Verified outputs");
    expect(view.getByText("report.md")).toBeTruthy();
    expect(textOf(view.container, ".triage-footer")).not.toContain("2m");
    expect(view.getByTitle("Active time and recorded duration").textContent).toContain("2m");
  });

  it("renders running cards with a state anchor, explicit status label, and accessible name", () => {
    const task = makeSnapshot("task-status", {
      title: "Status marker", workerOnline: true,
      status: "running",
    });
    const { container } = renderCard(task);
    const anchor = container.querySelector(".task-card-status");
    const node = container.querySelector(".triage-open");

    expect(anchor?.getAttribute("data-status")).toBe("running");
    expect(anchor?.textContent).toBe("Running");
    expect(anchor?.getAttribute("aria-label")).toBe("Running");
    expect(node?.getAttribute("aria-label")).toContain("Running");
  });

  it("renders a draft as captured but not released, never as a held execution", () => {
    const task = makeSnapshot("task-draft", {
      title: "Captured idea",
      status: "draft",
    });
    const { container } = renderCard(task);

    // Draft gets its own captured marker; the Held lock and tooltip never appear.
    expect(container.querySelector('.task-card-status[data-status="draft"]')).not.toBeNull();
    expect(container.querySelector('.task-card-status[data-status="held"]')).toBeNull();
    expect(statusName(container)).toBe("Draft");
    expect(textOf(container, ".triage-body")).not.toContain("Not released for execution");
    expect(container.querySelector(".triage-owner")).toBeNull();
    expect(textOf(container, ".draft-trigger")).toBe("Manual trigger");
    expect(container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("Manual trigger");
  });

  it("keeps the same facts and compact terminal footprint when selected", () => {
    const task = makeSnapshot("task-stable", {
      title: "Stable card",
      status: "finished",
      createdAtMs: CREATED_MS,
      finishedAtMs: CREATED_MS + 125_000,
      updatedAtMs: CREATED_MS + 125_000,
      activityCount: 9,
    });

    const unselected = renderCard(task, false);
    const unselectedNode = unselected.container.querySelector<HTMLElement>(".atlas-node");
    const facts = visibleFacts(unselected.container);
    expect(facts).toEqual(["", "Stable card", ""]);
    expect(unselectedNode?.dataset.outcome).toBe("done");
    expect(unselectedNode?.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("2m 5s");
    expect(unselectedNode?.style.width).toBe("320px");
    expect(unselectedNode?.style.height).toBe("104px");
    unselected.unmount();

    const selected = renderCard(task, true);
    const selectedNode = selected.container.querySelector<HTMLElement>(".atlas-node");
    expect(selectedNode?.getAttribute("data-selected")).toBe("true");
    expect(visibleFacts(selected.container)).toEqual(facts);
    expect(selectedNode?.style.width).toBe("320px");
    expect(selectedNode?.style.height).toBe("104px");
  });

  it("explains Idle even when all reported steps are complete", () => {
    const { container } = renderCard(makeSnapshot("waiting", {
      status: "idle", workerOnline: true, controlAvailable: true, rounds: rounds(6, 6),
    }));
    expect(textOf(container, ".triage-body")).toContain("6/6 steps");
    expect(textOf(container, ".triage-body")).toContain("Slot occupied");
    expect(container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("between Rounds");
  });

  it("moves from Round step counts to compact elapsed archive when the Snapshot finishes", () => {
    const dispatched = makeSnapshot("task-running", {
      title: "Long running",
      workerOnline: true,
      status: "running",
      createdAtMs: CREATED_MS,
      updatedAtMs: CREATED_MS + 30_000,
      rounds: rounds(3, 5),
    });

    const view = renderCard(dispatched, true);
    expect(view.container.querySelector(".triage-body, .task-card-step")).toBeNull();
    expect(view.container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("3/5");

    const finished = {
      ...dispatched,
      status: "finished" as const,
      finishedAtMs: CREATED_MS + 185_000,
      updatedAtMs: CREATED_MS + 185_000,
    };
    view.rerender(cardElement(finished, true));

    const node = view.container.querySelector<HTMLElement>(".atlas-node");
    expect(node?.style.height).toBe("104px");
    expect(view.container.querySelector(".triage-open")?.getAttribute("aria-label")).toMatch(/Long running.*Finished.*3m 5s.*3\/5 steps/);
    expect(view.queryByRole("progressbar")).toBeNull();
    // No Result excerpt or StepSegments leak back onto the card, and a
    // terminal Task never shows an active progress frontier.
    expect(view.container.querySelector(".atlas-node-document")).toBeNull();
    expect(view.container.querySelectorAll('.task-card-step[data-state="next"]')).toHaveLength(0);
  });

  it("surfaces activity count, subtree progress, and an offline Worker honestly", () => {
    const task = makeSnapshot("task-rich", {
      title: "Rich snapshot card",
      status: "running",
      claimedWorkerId: "DWK66XEHX3X2QJ67",
      slotId: "slot-2",
      executorKind: "codex",
      activityCount: 113,
      sourceTaskId: "task-prev",
      subtree: { total: 5, draft: 0, finished: 2, failed: 0, starting: 0, running: 0, idle: 0, closing: 0, queued: 1, held: 1, cancelled: 0 },
    });
    const { container } = render(
      <AtlasTaskNode
        task={task}
        x={0}
        y={0}
        selected={false}
        hovered={false}
        dragging={false}
        dimmed={false}
        density="regular"
        worker={makeWorker("DWK66XEHX3X2QJ67", {
          name: "local",
          online: false,
        })}
        onHover={NOOP}
        onSelect={NOOP}
      />,
    );


    expect(container.querySelector(".triage-owner, .triage-body, .triage-metrics")).toBeNull();
    expect(container.querySelector(".atlas-node")?.getAttribute("style")).toContain("height: 120px");
    expect(container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("Slot 2");
    expect(textOf(container, ".task-card-status")).toBe("Last observed · Running");
    expect(container.querySelector(".task-card-status")?.getAttribute("data-stale")).toBe("true");
  });

  it("explains cancellation instead of repeating the original prompt", () => {
    const task = makeTaskRecord("stopped", {
      status: "cancelled", cancelReason: "Replaced by a follow-up", task: { prompt: "Original instructions" },
      rounds: rounds(1, 4),
    });
    const view = render(<TaskCard presentation={selectTaskPresentation(task)} />);
    expect(view.getByText("Replaced by a follow-up")).toBeTruthy();
    expect(view.queryByText("Original instructions")).toBeNull();
    expect(view.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("1");
  });

  it("never fabricates a cancelled duration and formats a recorded one once", () => {
    const cancelled = makeSnapshot("task-cancelled", {
      title: "Cancelled later",
      status: "cancelled",
      createdAtMs: CREATED_MS,
      // `updatedAtMs` keeps moving after the cancellation; it is not an end stamp.
      updatedAtMs: CREATED_MS + 3 * 86_400_000,
      finishedAtMs: null,
      cancelState: "confirmed",
    });
    const noRecord = renderCard(cancelled);
    expect(visibleFacts(noRecord.container)).toEqual(["Cancelled", "Cancelled later", ""]);
    expect(textOf(noRecord.container, ".triage-body")).not.toMatch(/\d/);
    noRecord.unmount();

    // A finished Task has a real end stamp and uses the shared formatter.
    const finished = makeSnapshot("task-finished", {
      title: "Finished later",
      status: "finished",
      createdAtMs: CREATED_MS,
      finishedAtMs: CREATED_MS + 305_000,
    });
    const withRecord = renderCard(finished);
    expect(withRecord.container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain(
      formatDuration(CREATED_MS, CREATED_MS + 305_000),
    );
    expect(withRecord.container.textContent).not.toContain("5m 5s");
  });

  it("keeps the executor in the completed card accessible description", () => {
    const task = makeSnapshot("task-compact-tokens", {
      title: "Compact metadata",
      executorKind: "claude",
      status: "finished",
      spaceId: "general",
      claimedWorkerId: "wkr_meta",
      createdAtMs: CREATED_MS,
      finishedAtMs: CREATED_MS + 125_000,
      archivedAtMs: CREATED_MS + 130_000,
      rounds: rounds(4, 5),
    });
    const { container } = render(
      <AtlasTaskNode
        task={task}
        x={0}
        y={0}
        selected={false}
        hovered={false}
        dragging={false}
        dimmed={false}
        density="regular"
        worker={makeWorker("wkr_meta", { name: "local" })}
        onHover={NOOP}
        onSelect={NOOP}
      />,
    );

    expect(container.querySelector(".triage-executor")).toBeNull();
    expect(container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("Harness Claude");
    expect(container.querySelector(".task-card-space")).toBeNull();
    // Archived stays a quiet data flag instead of a visible token.
    expect(container.querySelector(".atlas-node")?.getAttribute("data-archived")).toBe("true");
    expect(container.textContent).not.toContain("Archived");
  });

  it("exposes truthful zoomed-out facts without fabricating missing progress", () => {
    const withSteps = makeSnapshot("task-micro-steps", {
      title: "Micro with steps",
      status: "finished",
      executorKind: "codex",
      rounds: rounds(4, 5),
    });
    const view1 = renderCard(withSteps);
    expect(view1.container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("4/5 steps");
    expect(view1.container.querySelector(".atlas-outcome-time")?.textContent).toBeTruthy();
    expect(view1.container.querySelector(".triage-executor")).toBeNull();
    view1.unmount();

    const withoutSteps = makeSnapshot("task-micro-no-steps", {
      title: "Micro without steps",
      status: "finished",
      executorKind: null,
      rounds: emptyRoundStats(),
    });
    const view2 = renderCard(withoutSteps);
    expect(view2.container.querySelector(".task-card-steps")).toBeNull();
    expect(view2.container.querySelector(".triage-executor")).toBeNull();
    expect(view2.container.querySelector(".atlas-outcome-time")?.textContent).toBeTruthy();
    view2.unmount();

    const heldBlocked = makeSnapshot("task-micro-held", {
      title: "Held waiting on dep",
      status: "held",
      blockedBy: [{ taskId: "dep-alpha-001", status: "running", condition: "finished" as const }],
    });
    const view3 = renderCard(heldBlocked);
    expect(view3.container.querySelector(".triage-body")?.textContent).toContain("Waiting for completion");
    expect(view3.container.querySelector(".triage-open")?.getAttribute("aria-label")).toContain("Blocked by");
    view3.unmount();

    const cancelledWithSteps = makeSnapshot("task-micro-cancelled", {
      title: "Cancelled after 6/6 steps",
      status: "cancelled",
      cancelState: "uncertain",
      rounds: rounds(6, 6),
    });
    const view4 = renderCard(cancelledWithSteps);
    expect(view4.container.querySelector(".atlas-cancel-label")?.textContent).toBe("Uncertain");
    expect(view4.container.querySelector('.task-card-step[data-state="next"]')).toBeNull();
  });

  it("does not guess worker preferences before routing is known", () => {
    const task = makeSnapshot("task-pref", {
      title: "Preferred only",
      status: "queued",
    });
    const { container } = render(
      <AtlasTaskNode
        task={task}
        x={0}
        y={0}
        selected={false}
        hovered={false}
        dragging={false}
        dimmed={false}
        density="regular"
        worker={undefined}
        onHover={NOOP}
        onSelect={NOOP}
      />,
    );
    expect(container.querySelector(".triage-owner")?.textContent).toBe("…");
    expect(textOf(container, ".triage-body")).toBe("Checking worker availability…");
  });

  it("keeps short Task identity available through the accessible name", () => {
    const task = makeSnapshot("task-identity", { title: "Identity", status: "queued" });
    const { container } = renderCard(task);
    expect(container.textContent).toContain(`#${task.id.slice(-6)}`);
  });

  it("names a finished group without claim, result, or a self-counted subtree", () => {
    const task = makeSnapshot("task-group", {
      kind: "coordination",
      status: "finished",
      title: "Release group",
      subtree: { total: 2, draft: 0, held: 0, queued: 0, starting: 0, running: 0, idle: 0, closing: 0, finished: 1, failed: 0, cancelled: 1 },
    });
    const { container } = renderCard(task);
    const label = container.querySelector(".triage-open")?.getAttribute("aria-label") ?? "";

    expect(statusName(container)).toBe("Group finished");
    expect(container.querySelector(".atlas-node")?.getAttribute("data-kind")).toBe("coordination");
    expect(container.querySelector(".triage-owner")?.textContent).toBe("");
    expect(textOf(container, ".triage-body")).toContain("Every child Task ended");
    expect(label).not.toContain("Unclaimed");
    expect(label).toContain("2 descendants");
    expect(container.textContent).toContain("1 of 2 subtasks finished");
  });

  it("states an empty pending group from the served counts", () => {
    const task = makeSnapshot("task-empty", {
      kind: "coordination",
      status: "pending",
      title: "Empty group",
      subtree: { total: 0, draft: 0, held: 0, queued: 0, starting: 0, running: 0, idle: 0, closing: 0, finished: 0, failed: 0, cancelled: 0 },
    });
    const { container } = renderCard(task);

    expect(statusName(container)).toBe("Group pending");
    expect(textOf(container, ".triage-body")).toContain("No executions in this group");
  });
});

it("weights all reported steps and refuses partial or invalid estimates", () => {
  const steps = [1, 2, 3, 4, 5].map(index => ({ index, title: String(index), estimateMin: index,
    status: index === 1 ? "done" as const : index === 2 ? "skipped" as const : "running" as const }));
  expect(weightedPlan(steps, 5)?.ratio).toBe(3 / 15);
  expect(weightedPlan(steps, 6)).toBeUndefined();
  expect(weightedPlan([], 0)).toBeUndefined();
  expect(weightedPlan([{ ...steps[0], estimateMin: 0 }], 1)).toBeUndefined();
});

it("uses compact below 55%, regular through 115%, and expanded above 115%", () => {
  expect([.5, .549, .55, 1, 1.1, 1.15, 1.151, 1.3].map(densityFor)).toEqual([
    "compact", "compact", "regular", "regular", "regular", "regular", "expanded", "expanded",
  ]);
});
