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
  resultMarkdown: "# Done\n\nThe work is present.",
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
    expect(screen.getByRole("button", { name: "View Result" })).toBeTruthy();
  });

  it("opens the complete execution history in place and returns to the task", async () => {
    const view = renderPanel();
    fireEvent.click(screen.getByRole("button", { name: /执行详情/ }));
    const back = screen.getByRole("button", { name: "← 返回任务" });
    expect(back).toBeTruthy();
    await waitFor(() => expect(document.activeElement).toBe(back));
    expect(view.container.querySelector('[aria-label="Task execution details"]')).toBeTruthy();
    expect(screen.getByText("Activity")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "← 返回任务" }));
    await waitFor(() => expect(document.activeElement?.textContent).toContain("执行详情"));
    expect(screen.getByRole("button", { name: "View Result" })).toBeTruthy();
    expect(view.container.querySelector('[aria-label="Task execution details"]')).toBeNull();
  });

  it("restores the Task scroll position after the diagnostics view", () => {
    const view = renderPanel();
    const body = view.container.querySelector<HTMLElement>(".detail-body");
    expect(body).not.toBeNull();
    if (body !== null) {
      body.scrollTop = 120;
      fireEvent.scroll(body);
    }
    fireEvent.click(screen.getByRole("button", { name: /执行详情/ }));
    fireEvent.click(screen.getByRole("button", { name: "← 返回任务" }));
    const restored = view.container.querySelector<HTMLElement>(".detail-body");
    expect(restored).not.toBeNull();
    expect(restored?.scrollTop).toBe(120);
  });

  it("only loads Activity after opening diagnostics", async () => {
    const client = new HubClient({ baseUrl: "http://localhost", token: "test" });
    const read = vi.spyOn(client, "getTaskActivity").mockResolvedValue({
      taskId: "with-events", items: [{seq: 0, kind: "prompt", text: "startup"}], truncated: false,
    });
    renderPanel(makeTaskRecord("with-events", { status: "finished", activityCount: 1 }), client);
    expect(read).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "执行详情" }));
    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
  });

  it("opens the exact original prompt in a native dialog from the header action", () => {
    const prompt = "Original request\n\nKeep this text exact.";
    const view = renderPanel(makeTaskRecord("requirements", {
      status: "finished",
      task: { ...makeTaskRecord("template").task, prompt },
    }));
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "原始任务要求" }));
    const dialog = screen.getByRole("dialog", { name: "原始任务要求" }) as HTMLDialogElement;
    expect(dialog.tagName).toBe("DIALOG");
    expect(dialog.open).toBe(true);
    expect(dialog.querySelector("pre")?.textContent).toBe(prompt);

    fireEvent.click(screen.getByRole("button", { name: "复制原始任务要求" }));
    expect(view.onCopyText).toHaveBeenCalledWith("Prompt", prompt);

    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("omits the original-prompt action when the prompt is empty", () => {
    renderPanel(makeTaskRecord("no-requirements", {
      task: { ...makeTaskRecord("template").task, prompt: "  \n " },
    }));
    expect(screen.queryByRole("button", { name: "原始任务要求" })).toBeNull();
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
    expect(read).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "执行详情" }));
    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
  });
});
