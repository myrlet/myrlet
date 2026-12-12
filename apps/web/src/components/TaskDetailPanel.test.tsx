import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "../api/client";
import { makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { TaskDetailPanel } from "./TaskDetailPanel";

afterEach(cleanup);

// jsdom exposes the dialog element but not the modal methods; the panel only
// needs the open attribute plus the close event React listens for.
if (typeof HTMLDialogElement.prototype.showModal !== "function") {
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
    this.open = true;
  };
}
if (typeof HTMLDialogElement.prototype.close !== "function") {
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) {
    if (!this.open) return;
    this.open = false;
    this.dispatchEvent(new Event("close"));
  };
}

function renderPanel(task = makeTaskRecord("task-unified", {
  status: "finished",
  finishedAtMs: 2_000,
  deliverable: {
    summary: null,
    result: { markdown: "# Done\n\nThe work is present.", sha256: "a".repeat(64), recordedAtMs: 1_900 },
    artifacts: [],
    links: [],
  },
  task: { ...makeTaskRecord("template").task, prompt: "Original request" },
}), client: HubClient | null = null) {
  const onCopyText = vi.fn();
  const view = render(
    <TaskDetailPanel
      selectedTaskId={task.id}
      summary={makeSnapshot(task.id, { status: task.status })}
      task={task}
      tree={null}
      loading={false}
      error={null}
      onClose={vi.fn()}
      onSelectTask={vi.fn()}
      onCopyText={onCopyText}
      onRetry={vi.fn()}
      onDismissError={vi.fn()}
      clientRef={{ current: client }}
      onOpenReport={vi.fn()}
    />,
  );
  return { ...view, onCopyText };
}

describe("TaskDetailPanel unified task view", () => {
  it("renders Overview and Activity tabs with Overview active by default", () => {
    const view = renderPanel();
    const tabs = view.container.querySelectorAll('[role="tab"]');
    expect(tabs).toHaveLength(2);
    expect(screen.getByRole("tab", { name: "Overview" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tab", { name: /Activity/ }).getAttribute("aria-selected")).toBe("false");
    expect(screen.queryByRole("tab", { name: "Result" })).toBeNull();
    expect(screen.getByRole("button", { name: "View result" })).toBeTruthy();
  });

  it("switches to the Activity tab and back to Overview", () => {
    renderPanel();
    const overviewTab = screen.getByRole("tab", { name: "Overview" });
    const activityTab = screen.getByRole("tab", { name: /Activity/ });
    expect(activityTab.getAttribute("aria-selected")).toBe("false");

    fireEvent.click(activityTab);
    expect(activityTab.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByText(/No Activity captured/)).toBeTruthy();

    fireEvent.click(overviewTab);
    expect(overviewTab.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("button", { name: "View result" })).toBeTruthy();
  });

  it("keeps the Task scroll position when switching tabs", () => {
    const view = renderPanel();
    const body = view.container.querySelector<HTMLElement>(".detail-body");
    expect(body).not.toBeNull();
    if (body !== null) {
      body.scrollTop = 120;
      fireEvent.scroll(body);
    }
    fireEvent.click(screen.getByRole("tab", { name: /Activity/ }));
    fireEvent.click(screen.getByRole("tab", { name: "Overview" }));
    const restored = view.container.querySelector<HTMLElement>(".detail-body");
    expect(restored).not.toBeNull();
    expect(restored?.scrollTop).toBe(120);
  });

  it("only loads Activity after opening the Activity tab", async () => {
    const client = new HubClient({ baseUrl: "http://localhost" });
    const read = vi.spyOn(client, "getTaskActivity").mockResolvedValue({
      taskId: "with-events",
      items: [
        {
          seq: 0,
          kind: "message",
          data: { role: "user", status: "completed", text: "startup" },
        },
      ],
      truncated: false,
    });
    renderPanel(makeTaskRecord("with-events", { status: "finished", activityCount: 1 }), client);
    expect(read).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("tab", { name: /Activity/ }));
    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
  });

  it("shows the exact original prompt inline as Markdown, clamped to three lines, and copies it", async () => {
    // jsdom reports zero heights; make the clamp measurement deterministic.
    const clampHeight = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(54);
    const contentHeight = vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(72);
    const prompt = "Original request\n\nKeep this text exact.";
    const view = renderPanel(makeTaskRecord("requirements", {
      status: "finished",
      task: { ...makeTaskRecord("template").task, prompt },
    }));
    const disclosure = view.container.querySelector<HTMLElement>(".inline-task-desc");
    expect(disclosure).not.toBeNull();
    expect(screen.getByText("Task instructions")).toBeTruthy();
    expect(view.container.querySelector(".inline-task-desc-clamp")?.textContent).toBe(prompt);

    fireEvent.click(screen.getByRole("button", { name: "Show more" }));
    await waitFor(() => {
      expect(disclosure!.querySelector(".inline-task-desc-body")?.textContent).toContain("Original request");
      expect(disclosure!.querySelector(".inline-task-desc-body")?.textContent).toContain("Keep this text exact.");
    });
    clampHeight.mockRestore();
    contentHeight.mockRestore();

    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    expect(view.onCopyText).toHaveBeenCalledWith("Task instructions", prompt);
  });

  it("omits the instructions when the prompt is empty", () => {
    renderPanel(makeTaskRecord("no-requirements", {
      task: { ...makeTaskRecord("template").task, prompt: "  \n " },
    }));
    expect(screen.queryByText("Task instructions")).toBeNull();
  });

  it("previews a bounded tail for a dispatched Task and opens the full Activity on demand", async () => {
    const client = new HubClient({ baseUrl: "http://localhost" });
    const read = vi.spyOn(client, "getTaskActivity").mockResolvedValue({
      taskId: "dispatched", truncated: false,
      items: [{ seq: 23, kind: "message", data: { role: "assistant", status: "completed", text: "Verifying the build" } }],
    });
    const view = renderPanel(makeTaskRecord("dispatched", {
      status: "dispatched", activityCount: 24,
      run: { executorKind: "claude", model: null, sessionId: null, startedAtMs: 1_000, endedAtMs: null, usage: null },
    }), client);
    expect(await screen.findByText("Verifying the build")).toBeTruthy();
    expect(read).toHaveBeenCalledWith("dispatched", 11, 12, expect.any(AbortSignal));
    expect(view.container.querySelector(".execution-timeline")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open Activity" }));
    await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
    expect(screen.getByRole("tab", { name: /Activity/ }).getAttribute("aria-selected")).toBe("true");
  });

  it("surfaces a failed final Harness turn as an observation, not a Task verdict", () => {
    renderPanel(makeTaskRecord("harness-failed", {
      status: "finished",
      run: {
        executorKind: "codex",
        model: null,
        sessionId: null,
        startedAtMs: 1_000,
        endedAtMs: 2_000,
        endOutcome: "failed",
        usage: null,
      },
    }));

    expect(screen.getByText("Harness failed")).toBeTruthy();
    expect(screen.getByText("Finished")).toBeTruthy();
  });

  it("shows blocking dependency status from blockedBy on held tasks (UX-001)", () => {
    const base = makeTaskRecord("held-task");
    renderPanel(makeTaskRecord("held-task", {
      status: "held",
      task: { ...base.task, dependencies: ["dep-draft-001"] },
      blockedBy: [{ taskId: "dep-draft-001", status: "draft" }],
    }));
    const relations = screen.getByRole("region", { name: "Relations" });
    expect(within(relations).getByText("Upstream (1)")).toBeTruthy();
    const blocker = within(relations).getByRole("button", {
      name: /upstream Task dep-draft-001 \(Draft\)/,
    });
    expect(blocker.getAttribute("title")).toBe("dep-draft-001");
  });

  it("shows required capabilities on queued tasks (UX-002)", () => {
    const base = makeTaskRecord("queued-task");
    renderPanel(makeTaskRecord("queued-task", {
      status: "queued",
      task: {
        ...base.task,
        routing: { ...base.task.routing, requiredCapabilities: ["xcode", "gpu"] },
      },
    }));
    expect(screen.getByText("Required capabilities")).toBeTruthy();
    expect(screen.getByText("xcode")).toBeTruthy();
    expect(screen.getByText("gpu")).toBeTruthy();
  });

  it("states unrecorded cancel answer honestly and never offers lifecycle commands", () => {
    renderPanel(makeTaskRecord("cancelled-task", {
      status: "cancelled",
      cancelState: null,
      cancelReason: "Operator stopped it",
    }));
    expect(screen.getByText("Cancellation answer not recorded")).toBeTruthy();
    expect(screen.getByText("Reason: Operator stopped it")).toBeTruthy();

    cleanup();
    renderPanel(makeTaskRecord("draft-task", { status: "draft" }));
    expect(screen.getByText("Not released for execution")).toBeTruthy();
    expect(screen.queryByText(/myrlet trigger draft-task/)).toBeNull();
  });

  it("switches Overview and Activity tabs with ArrowRight and exposes tabpanel ARIA (UX-006)", () => {
    renderPanel();
    const overviewTab = screen.getByRole("tab", { name: "Overview" });
    const activityTab = screen.getByRole("tab", { name: /Activity/ });
    expect(overviewTab.getAttribute("aria-controls")).toBeTruthy();
    expect(screen.getByRole("tabpanel")).toBeTruthy();

    fireEvent.keyDown(overviewTab, { key: "ArrowRight" });
    expect(activityTab.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tabpanel").getAttribute("aria-labelledby")).toBe(activityTab.id);
  });

  it("shows an Archived badge and honest retention note when archivedAtMs is set", () => {
    renderPanel(makeTaskRecord("archived-task", {
      status: "finished",
      archivedAtMs: Date.now() - 3_600_000,
    }));
    expect(screen.getByText("Archived")).toBeTruthy();
    const archivedNote = screen.getByText(/Hub retains full record; Worker may prune its local directory only after 72h and safety checks; the Hub does not observe that cleanup/);
    expect(archivedNote.classList.contains("exec-summary-archived")).toBe(true);
    expect(archivedNote.textContent).not.toContain("cleans up");
  });

  it("never fabricates 0/0 or an empty progress bar when a dispatched Task has no reported plan", () => {
    renderPanel(makeTaskRecord("running-no-plan", {
      status: "dispatched",
      progress: null,
    }));
    expect(screen.getByText("Not reported")).toBeTruthy();
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(screen.queryByText(/0\/0/)).toBeNull();

    cleanup();
    renderPanel(makeTaskRecord("running-empty-plan", {
      status: "dispatched",
      progress: [],
    }));
    expect(screen.getByText("Empty plan")).toBeTruthy();
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(screen.queryByText(/0\/0/)).toBeNull();
  });
});
