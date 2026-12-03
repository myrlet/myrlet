import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "../api/client";
import { makeSnapshot, makeTaskRecord } from "../test/fixtures";
import { TaskDetailPanel } from "./TaskDetailPanel";

afterEach(cleanup);

function renderPanel(task = makeTaskRecord("task-unified", {
  status: "finished",
  finishedAtMs: 2_000,
  resultMarkdown: "# Done\n\nThe work is present.",
  task: { ...makeTaskRecord("template").task, prompt: "Original request" },
}), client: HubClient | null = null) {
  return render(
    <TaskDetailPanel
      selectedTaskId={task.id}
      summary={makeSnapshot(task.id, { status: task.status })}
      task={task}
      tree={null}
      loading={false}
      error={null}
      onClose={vi.fn()}
      onSelectTask={vi.fn()}
      onCopyText={vi.fn()}
      onRetry={vi.fn()}
      onDismissError={vi.fn()}
      clientRef={{ current: client }}
      onOpenReport={vi.fn()}
    />,
  );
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

  it("keeps the original prompt and copy action behind a closed disclosure", () => {
    const view = renderPanel();
    const prompt = screen.getByText("任务说明").closest("details");
    expect(prompt?.open).toBe(false);
    expect(view.container.querySelector(".brief-prompt-text")?.textContent).toBe("Original request");
  });
});
