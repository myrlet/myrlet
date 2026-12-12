import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "../../api/client";
import type { ArtifactMetadata, TaskRecord, WorkerRecord } from "../../api/types";
import { makeTaskRecord, makeTree, makeWorker, makeSnapshot } from "../../test/fixtures";
import { ResultAndArtifacts } from "./ResultAndArtifacts";
import { UnifiedTaskPanel } from "./UnifiedTaskPanel";

afterEach(cleanup);

function renderPanel(task: TaskRecord, overrides: Partial<Parameters<typeof UnifiedTaskPanel>[0]> = {}) {
  const onOpenReport = vi.fn();
  const onOpenDetails = vi.fn();
  const onCopyText = vi.fn();
  const onSelectTask = vi.fn();
  const panel = (record: TaskRecord) => (
    <UnifiedTaskPanel
      task={record}
      progressSummary={null}
      tree={null}
      onOpenReport={onOpenReport}
      onOpenDetails={onOpenDetails}
      onCopyText={onCopyText}
      onSelectTask={onSelectTask}
      {...overrides}
    />
  );
  const view = render(panel(task));
  return {
    ...view,
    onOpenReport,
    onCopyText,
    onSelectTask,
    refresh: (record: TaskRecord) => view.rerender(panel(record)),
  };
}

function artifact(id: string, name: string, overrides: Partial<ArtifactMetadata> = {}): ArtifactMetadata {
  return { id, name, mediaType: "text/plain", sizeBytes: 12, sha256: "a".repeat(64), ...overrides };
}

describe("UnifiedTaskPanel", () => {
  it("shows only Overview | Activity tabs, with Overview active by default", () => {
    renderPanel(makeTaskRecord("tabs"));
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((tab) => tab.textContent)).toEqual(["Overview", "Activity"]);
    expect(screen.getByRole("tab", { name: "Overview" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.queryByRole("tab", { name: "Result" })).toBeNull();
  });

  it("renders Overview alone without a tab row or tabpanel when overviewOnly", () => {
    const view = renderPanel(makeTaskRecord("only", {
      status: "dispatched",
      progress: [{ index: 1, title: "Compile", status: "running", estimateMin: 1 }],
    }), { overviewOnly: true });
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.queryByRole("tabpanel")).toBeNull();
    expect(screen.getByRole("region", { name: "Execution plan" })).toBeTruthy();
    expect(view.container.querySelector(".unified-task-panel")?.getAttribute("data-overview-only")).toBe("true");
  });

  it("leads with lifecycle signals and names held blockers in Relations", () => {
    const view = renderPanel(makeTaskRecord("held", {
      status: "held",
      blockedBy: [
        { taskId: "dep-draft-001", status: "draft" },
        { taskId: "dep-held-002", status: "held" },
      ],
    }));
    const diagnosis = screen.getByRole("region", { name: "Blocked by 2 upstream tasks" });
    const relations = screen.getByRole("region", { name: "Relations" });
    expect(within(relations).getByText("Upstream (2)")).toBeTruthy();
    const blocker = within(diagnosis).getAllByRole("button")[0];
    expect(blocker.getAttribute("title")).toBe("dep-draft-001");
    fireEvent.click(blocker);
    expect(view.onSelectTask).toHaveBeenCalledWith("dep-draft-001");
  });

  it("deduplicates blockers in the compact upstream list", () => {
    const held = makeTaskRecord("held-once", {
      status: "held",
      blockedBy: [{ taskId: "dep-draft-001", status: "draft" }],
      task: { ...makeTaskRecord("template").task, dependencies: ["dep-draft-001"] },
    });
    const blocker = makeTaskRecord("dep-draft-001", { status: "draft" });
    renderPanel(held, {
      tree: makeTree("held-once", [held, blocker]),
    });
    const relations = screen.getByRole("region", { name: "Relations" });
    expect(within(relations).getByText("Upstream (1)")).toBeTruthy();
    expect(within(relations).getAllByRole("button")).toHaveLength(1);
    expect(screen.getByRole("region", { name: "Blocked by 1 upstream task" })).toBeTruthy();
    expect(screen.queryByText(/Standalone task/)).toBeNull();
  });

  it.each(["queued", "held"] as const)("prioritizes the capability gap for a %s Task", (status) => {
    const base = makeTaskRecord(status);
    renderPanel(makeTaskRecord(status, {
      status,
      blockedBy: status === "held" ? [{ taskId: "upstream", status: "draft" }] : [],
      task: {
        ...base.task,
        routing: { ...base.task.routing, requiredCapabilities: ["gpu"] },
      },
    }), {
      workerRecords: [{
        workerId: "worker-a",
        online: true,
        revoked: false,
        approval: "approved",
        permissionTier: "worker",
        activeTasks: 0,
        name: null,
        roles: [],
        inventory: { slots: 2, capabilities: ["xcode"], executors: [{ kind: "claude", models: [] }] },
        unknownCapabilities: [],
        lastSeenAtMs: 1,
        metrics: { latest: null, freshness: "neverReported" },
      }],
    });
    expect(screen.getByRole("heading", { name: "Missing capability" })).toBeTruthy();
  });

  it("shows the capability difference, opens Routing and links to the Worker inventory", () => {
    const onInspectWorkers = vi.fn();
    const base = makeTaskRecord("routing");
    const { container } = renderPanel(makeTaskRecord("routing", {
      status: "queued",
      task: {
        ...base.task,
        routing: { requiredCapabilities: ["cpu", "gpu"], preferredWorkerId: "worker", preferredExecutorKind: "claude" },
        execution: { ...base.task.execution, timeoutSeconds: 75 },
      },
    }), {
      onInspectWorkers,
      workerRecords: [makeWorker("worker", { name: "local", inventory: { slots: 1, capabilities: ["cpu"], executors: [] } })],
    });
    expect(container.querySelector('[data-missing="false"]')?.textContent).toContain("cpu");
    expect(container.querySelector('[data-missing="true"]')?.textContent).toContain("gpu");
    expect(container.querySelector(".overview-routing")?.hasAttribute("open")).toBe(true);
    expect(screen.getByText("75s")).toBeTruthy();
    expect(screen.getByText("Pref local · Claude")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Inspect workers" }));
    expect(onInspectWorkers).toHaveBeenCalledOnce();
  });

  it("includes the reported progress and both relation directions for a held Task", () => {
    const { onSelectTask } = renderPanel(makeTaskRecord("held", {
      status: "held", blockedBy: [{ taskId: "up", status: "dispatched" }],
      task: { dependencies: ["up"] },
    }), { snapshotTasks: [
      makeSnapshot("up", { title: "Compile", status: "dispatched", progressSummary: { totalSteps: 4, resolvedSteps: 1, percentage: 25 } }),
      makeSnapshot("down", { title: "Publish", dependencies: ["held"] }),
    ] });
    const card = screen.getByRole("region", { name: "Blocked by 1 upstream task" });
    expect(within(card).getByText(/1\/4 steps/)).toBeTruthy();
    fireEvent.click(within(card).getByRole("button"));
    expect(onSelectTask).toHaveBeenCalledWith("up");
    expect(screen.getByText("Upstream (1)")).toBeTruthy();
    expect(screen.getByText("Downstream (1)")).toBeTruthy();
  });

  it("never offers lifecycle commands in the Web UI", () => {
    renderPanel(makeTaskRecord("draft", { status: "draft" }));
    expect(screen.getByText("Not released for execution")).toBeTruthy();
    expect(screen.getByText("Draft")).toBeTruthy();
    expect(screen.queryByText(/myrlet trigger/)).toBeNull();
  });

  it("hides an empty plan before a Task runs and shows it once dispatched", () => {
    const view = renderPanel(makeTaskRecord("pre-run", { status: "queued" }));
    expect(screen.queryByRole("region", { name: "Execution plan" })).toBeNull();

    view.refresh(makeTaskRecord("pre-run", { status: "dispatched", progress: [] }));
    expect(screen.getByRole("region", { name: "Execution plan" })).toBeTruthy();
    expect(screen.getByText("Empty plan")).toBeTruthy();
  });

  it("keeps a final reported running step static for a terminal Task", () => {
    renderPanel(makeTaskRecord("terminal-step", {
      status: "finished",
      progress: [{ index: 1, title: "Publish", status: "running", estimateMin: 2 }],
    }));
    const plan = screen.getByRole("region", { name: "Execution plan" });
    expect(plan.getAttribute("data-historical")).toBe("true");
    expect(within(plan).getByText("Publish")).toBeTruthy();
    expect(plan.querySelector("[data-current]")).toBeNull();
    // A finished Task must not show a terminal spinner for its last step.
    expect(plan.querySelector(".overview-plan-running")).toBeNull();
  });

  it("shows Result and native summary only when present, clearly labeled apart", () => {
    const task = makeTaskRecord("finished", {
      status: "finished",
      deliverable: {
        summary: "Native assistant message",
        result: {
          markdown: "# Private report heading\n\nSee [PR #42](https://github.com/acme/repo/pull/42).",
          sha256: "a".repeat(64),
          recordedAtMs: 2100,
        },
        artifacts: [],
        links: [],
      },
    });
    const view = renderPanel(task);
    expect(screen.getByText("Hub result")).toBeTruthy();
    expect(screen.getByText("Harness summary")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Open full summary" })).toBeTruthy();
    expect(screen.getByText("Native assistant message")).toBeTruthy();
    expect(screen.getByText(/Private report heading/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "View result" }));
    expect(view.onOpenReport).toHaveBeenCalledWith(task.deliverable.result?.markdown, 2100);

    view.refresh({
      ...task,
      deliverable: { ...task.deliverable, summary: null, result: null },
    });
    expect(screen.queryByText("Hub result")).toBeNull();
    expect(screen.queryByText("Harness summary")).toBeNull();
    expect(screen.queryByRole("region", { name: "Result and artifacts" })).toBeNull();
  });

  it("uses an explicit empty fallback only when the caller supplies one", () => {
    const task = makeTaskRecord("empty");
    const { container } = render(
      <ResultAndArtifacts task={task} onOpenReport={vi.fn()} />,
    );
    expect(container.querySelector(".task-result-artifacts")).toBeNull();

    cleanup();
    render(
      <ResultAndArtifacts
        task={task}
        onOpenReport={vi.fn()}
        emptyFallback={<span>No result or artifacts yet</span>}
        showEmptyState
      />,
    );
    expect(screen.getByRole("region", { name: "Result and artifacts" })).toBeTruthy();
    expect(screen.getByText("No result or artifacts yet")).toBeTruthy();
  });

  it("previews code text inertly through the authorized artifact route", async () => {
    const client = new HubClient({ baseUrl: "http://localhost" });
    const read = vi
      .spyOn(client, "getTaskArtifact")
      .mockResolvedValue(new Blob(["<script>alert(1)</script>"], { type: "text/plain" }));
    const task = makeTaskRecord("artifacts", {
      status: "finished",
      deliverable: {
        summary: null,
        result: null,
        artifacts: [artifact("art_1", "build.ts", { mediaType: "text/plain" })],
        links: [],
      },
    });
    const view = renderPanel(task, { clientRef: { current: client } });
    fireEvent.click(screen.getByText("build.ts"));
    const preview = await screen.findByRole("region", { name: "Result and artifacts" });
    expect(await within(preview).findByText("<script>alert(1)</script>")).toBeTruthy();
    expect(view.container.querySelector("script")).toBeNull();
    expect(read).toHaveBeenCalledWith(task.id, "art_1", expect.any(AbortSignal));
  });

  it("keeps artifact download available for unsupported kinds", async () => {
    const client = new HubClient({ baseUrl: "http://localhost" });
    const read = vi.spyOn(client, "getTaskArtifact").mockResolvedValue(new Blob([new Uint8Array([0, 1])]));
    const task = makeTaskRecord("binary", {
      status: "finished",
      deliverable: {
        summary: null,
        result: null,
        artifacts: [artifact("art_bin", "bundle.zip", { mediaType: "application/zip", sizeBytes: 2048 })],
        links: [],
      },
    });
    renderPanel(task, { clientRef: { current: client } });
    fireEvent.click(screen.getByText("bundle.zip"));
    expect(await screen.findByText(/Preview is not available for this file type/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Download file" })).toBeTruthy();
    expect(read).not.toHaveBeenCalled();
  });

  it("keeps dependent resources, navigation, and archive observations", () => {
    const view = renderPanel(makeTaskRecord("archived", {
      status: "finished",
      archivedAtMs: Date.UTC(2026, 11, 1),
      task: {
        ...makeTaskRecord("template").task,
        dependencies: ["dep-1"],
        externalReferences: ["https://github.com/acme/demo/issues/2"],
      },
    }), {
      taskLabels: new Map([["dep-1", "Upstream thing"]]),
    });
    expect(screen.getByText(/Hub retains full record/)).toBeTruthy();
    expect(screen.getByText("Related resources")).toBeTruthy();
    expect(screen.getByRole("link", { name: /Issue #2/ })).toBeTruthy();
    expect(view.container.querySelector(".detail-relations")).toBeTruthy();
  });

  it("shows the expand control only when the three-line clamp actually overflows", () => {
    const clampHeight = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(54);
    const contentHeight = vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(72);
    const prompt = "Original request\nsecond line\nthird line\nfourth line";
    const view = renderPanel(makeTaskRecord("instructions", {
      status: "finished",
      task: { ...makeTaskRecord("template").task, prompt },
    }));
    const clamp = view.container.querySelector(".inline-task-desc-clamp");
    expect(clamp?.textContent).toBe(prompt);

    clampHeight.mockRestore();
    contentHeight.mockRestore();
    fireEvent.click(screen.getByRole("button", { name: "Show more" }));
    expect(view.container.querySelector(".inline-task-desc-clamp")).toBeNull();
    expect(view.container.querySelector(".inline-task-desc-body")?.textContent).toContain("fourth line");

    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    expect(view.onCopyText).toHaveBeenCalledWith("Task instructions", prompt);
  });

  it("hides Show more for instructions that fit inside three lines", () => {
    const view = renderPanel(makeTaskRecord("instructions-short", {
      status: "finished",
      task: { ...makeTaskRecord("template").task, prompt: "Short request" },
    }));
    expect(view.container.querySelector(".inline-task-desc-clamp")?.textContent).toBe("Short request");
    expect(screen.queryByRole("button", { name: "Show more" })).toBeNull();
  });

  it("always renders Routing read-only and says when no preference is set", () => {
    renderPanel(makeTaskRecord("routing-empty", { status: "finished" }));
    const routing = screen.getByText("Routing").closest("details");
    expect(routing).not.toBeNull();
    expect(routing!.className).toContain("overview-routing");
    expect(within(routing as HTMLElement).getByText("No routing preferences · any matching Worker may claim")).toBeTruthy();
    expect(routing!.open).toBe(false);
  });

  it("expands Routing for a queued missing capability and respects manual disclosure", () => {
    const base = makeTaskRecord("routing-gap");
    const worker: WorkerRecord = {
      workerId: "worker-a",
      online: true,
      revoked: false,
      approval: "approved",
      permissionTier: "worker",
      activeTasks: 0,
      name: null,
      roles: [],
      inventory: { slots: 2, capabilities: ["xcode"], executors: [{ kind: "claude", models: [] }] },
      unknownCapabilities: [],
      lastSeenAtMs: 1,
      metrics: { latest: null, freshness: "neverReported" },
    };
    renderPanel(makeTaskRecord("routing-gap", {
      status: "queued",
      task: {
        ...base.task,
        routing: { ...base.task.routing, requiredCapabilities: ["gpu"] },
      },
    }), { workerRecords: [worker] });

    const routing = screen.getByText("Routing").closest("details");
    expect(routing).not.toBeNull();
    expect(routing!.open).toBe(true);
    fireEvent.click(routing!.querySelector("summary")!);
    expect(routing!.open).toBe(false);
    fireEvent.click(routing!.querySelector("summary")!);
    expect(routing!.open).toBe(true);
  });

  it("collapses routing metadata until opened", () => {
    const base = makeTaskRecord("routing");
    renderPanel(makeTaskRecord("routing", {
      status: "queued",
      task: {
        ...base.task,
        routing: { ...base.task.routing, requiredCapabilities: ["xcode"] },
      },
    }));
    const routing = screen.getByText("Routing").closest("details");
    expect(routing).not.toBeNull();
    expect(routing!.open).toBe(false);
    fireEvent.click(routing!.querySelector("summary")!);
    expect(routing!.open).toBe(true);
    expect(within(routing as HTMLElement).getByText("Required capabilities")).toBeTruthy();
  });

  it("states a confirmed cancellation once in a subtle structured banner", () => {
    const view = renderPanel(makeTaskRecord("cancelled-confirmed", {
      status: "cancelled",
      cancelState: "confirmed",
      cancelReason: "Superseded by a newer Task",
    }));
    const banner = view.container.querySelector('.status-banner[data-banner="cancelled"]');
    expect(banner?.textContent).toContain("Cancelled");
    expect(screen.getByText("Reason: Superseded by a newer Task")).toBeTruthy();
    expect(banner?.textContent).toContain("Cancel confirmed");
    // A cancelled Task with no reported plan renders no empty plan block.
    expect(screen.queryByRole("region", { name: "Execution plan" })).toBeNull();
  });

  it("renders the Harness summary as safe Markdown in the Overview section", async () => {
    const summary = "## Native summary\n\n**Bold** finding, <script>alert(1)</script>";
    const view = renderPanel(makeTaskRecord("summary-markdown", {
      status: "finished",
      deliverable: {
        summary,
        result: null,
        artifacts: [],
        links: [],
      },
    }));
    const summarySection = view.container.querySelector(".ra-summary") as HTMLElement;
    expect(await within(summarySection).findByRole("heading", { level: 2, name: "Native summary" })).toBeTruthy();
    expect(within(summarySection).getByText("Bold")).toBeTruthy();
    expect(view.container.querySelector("script")).toBeNull();
    // Raw HTML is dropped, not executed; its text stays inert and visible.
    expect(within(summarySection).getByText(/alert\(1\)/)).toBeTruthy();
  });

  it("renders one semantic level-3 heading for every real Overview section", () => {
    const task = makeTaskRecord("headings", {
      status: "finished",
      deliverable: {
        summary: "Native summary",
        result: { markdown: "# Result", sha256: "a".repeat(64), recordedAtMs: 1 },
        artifacts: [{ id: "art_1", name: "log.txt", mediaType: "text/plain", sizeBytes: 3, sha256: "b".repeat(64) }],
        links: [],
      },
      progress: [{ index: 1, title: "Step", status: "done", estimateMin: 1 }],
      task: { ...makeTaskRecord("template").task, prompt: "Do the work", dependencies: ["dep-1"] },
    });
    renderPanel(task);
    for (const name of ["Hub result", "Harness summary", "Artifacts", "Execution plan", "Task instructions", "Relations", "Routing"]) {
      expect(screen.getByRole("heading", { level: 3, name: new RegExp(`^${name}`) })).toBeTruthy();
    }
  });

  it("retains uncertain execution and archived observations", () => {
    const view = renderPanel(makeTaskRecord("uncertain", {
      status: "cancelled",
      cancelState: "uncertain",
      cancelReason: "Worker did not report a process outcome.",
    }));
    expect(view.container.textContent).toContain("Result unconfirmed");
    expect(view.container.querySelector(".status-banner")?.getAttribute("data-tone")).toBe("warn");
    expect(view.container.textContent).toContain("Worker did not report a process outcome.");
  });
});
