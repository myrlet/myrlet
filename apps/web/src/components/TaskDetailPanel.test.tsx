import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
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
  it("has no Overview or Activity tab navigation", () => {
    const view = renderPanel();
    expect(view.container.querySelector(".detail-tabs")).toBeNull();
    expect(view.container.querySelectorAll('[role="tab"]')).toHaveLength(0);
    expect(screen.getByRole("button", { name: "查看结果" })).toBeTruthy();
  });

  it("expands the complete execution history in place and collapses it", () => {
    const view = renderPanel();
    const toggle = screen.getByRole("button", { name: /执行明细/ });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(view.container.querySelector('[aria-label="执行明细"]')?.getAttribute("data-expanded")).toBe("true");
    expect(screen.getByText("已加载 0 / 0")).toBeTruthy();
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.getByRole("button", { name: "查看结果" })).toBeTruthy();
  });

  it("keeps the Task scroll position while the diagnostics expand", () => {
    const view = renderPanel();
    const body = view.container.querySelector<HTMLElement>(".detail-body");
    expect(body).not.toBeNull();
    if (body !== null) {
      body.scrollTop = 120;
      fireEvent.scroll(body);
    }
    fireEvent.click(screen.getByRole("button", { name: /执行明细/ }));
    fireEvent.click(screen.getByRole("button", { name: /执行明细/ }));
    const restored = view.container.querySelector<HTMLElement>(".detail-body");
    expect(restored).not.toBeNull();
    expect(restored?.scrollTop).toBe(120);
  });

  it("only loads Activity after opening diagnostics", async () => {
    const client = new HubClient({ baseUrl: "http://localhost", token: "test" });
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
    // The compact Recent Activity feed reads only its tail window on mount.
    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: /执行明细/ }));
    await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
  });

  it("shows the exact original prompt inline and copies it", () => {
    const prompt = "Original request\n\nKeep this text exact.";
    const view = renderPanel(makeTaskRecord("requirements", {
      status: "finished",
      task: { ...makeTaskRecord("template").task, prompt },
    }));
    const disclosure = view.container.querySelector<HTMLDetailsElement>(".inline-task-desc");
    expect(disclosure).not.toBeNull();
    expect(screen.getByText("任务说明")).toBeTruthy();
    fireEvent.click(disclosure!.querySelector("summary")!);
    expect(disclosure!.querySelector("pre")?.textContent).toBe(prompt);

    fireEvent.click(screen.getByRole("button", { name: "复制" }));
    expect(view.onCopyText).toHaveBeenCalledWith("任务说明", prompt);
  });

  it("omits the description when the prompt is empty", () => {
    renderPanel(makeTaskRecord("no-requirements", {
      task: { ...makeTaskRecord("template").task, prompt: "  \n " },
    }));
    expect(screen.queryByText("任务说明")).toBeNull();
  });

  it("keeps live activity and the timeline out of an ordinary dispatched panel", async () => {
    const client = new HubClient({ baseUrl: "http://localhost", token: "test" });
    const read = vi.spyOn(client, "getTaskActivity").mockResolvedValue({
      taskId: "dispatched", items: [], truncated: false,
    });
    const view = renderPanel(makeTaskRecord("dispatched", {
      status: "dispatched",
      activityCount: 1,
      run: { executorKind: "claude", model: null, sessionId: null, startedAtMs: 1_000, endedAtMs: null, usage: null },
    }), client);

    expect(view.container.querySelector(".live-activity")).toBeNull();
    expect(screen.queryByLabelText("最近执行活动")).toBeNull();
    expect(view.container.querySelector(".execution-timeline")).toBeNull();
    expect(screen.queryByText("执行时间线")).toBeNull();
    // Only the Recent Activity tail read runs before the user opens details.
    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole("button", { name: /执行明细/ }));
    await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
  });
});
