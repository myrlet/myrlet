import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ActivityItem } from "../../api/types";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { makeTaskRecord } from "../../test/fixtures";
import { archiveDownloadFilename } from "./activityFacts";
import { ActivityTabView } from "./ActivityTabView";

afterEach(cleanup);

function makeActivityState(items: readonly ActivityItem[]): TaskActivityState {
  return {
    items,
    loading: false,
    loadingMore: false,
    error: null,
    hasMore: false,
    loadMore: vi.fn(async () => undefined),
    retry: vi.fn(async () => undefined),
    awaitingFirstPage: false,
  };
}

describe("ActivityTabView 4-kind support and raw archive download", () => {
  const allKinds: readonly ActivityItem[] = [
    { seq: 0, kind: "message", text: "Planning the patch" },
    {
      seq: 1,
      kind: "toolCall",
      name: "Read",
      input: JSON.stringify({ file_path: "src/main.rs" }),
      output: "fn main() {}",
      isError: false,
      status: "completed",
    },
    {
      seq: 2,
      kind: "toolCall",
      name: "Bash",
      input: JSON.stringify({ command: "cargo test" }),
      output: "test failed: exit 101",
      isError: true,
      status: "completed",
    },
    {
      seq: 3,
      kind: "error",
      text: "Model rate limit exceeded\nRetry after 30s",
    },
    {
      seq: 4,
      kind: "notification",
      text: "Background worker heartbeat restored",
    },
  ];

  it("renders all 4 activity kinds, counts both Harness and tool errors, and filters every kind", () => {
    const task = makeTaskRecord("task-4kinds", {
      status: "finished",
      activityCount: allKinds.length,
    });
    const { container } = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(allKinds)}
        onCopyText={vi.fn()}
        hideTelemetry
      />,
    );

    // Error count includes both toolCall(isError: true) and kind: "error".
    expect(container.querySelector(".activity-count")?.textContent).toContain("2 条含错误");

    // Collapsed Harness error row shows first line of item.text (not "未记录输出") and has error styling.
    const harnessErrorRow = container.querySelector<HTMLElement>('li[data-seq="3"]');
    expect(harnessErrorRow?.getAttribute("data-kind")).toBe("error");
    expect(harnessErrorRow?.getAttribute("data-error")).toBe("true");
    expect(harnessErrorRow?.textContent).toContain("Harness 错误");
    expect(harnessErrorRow?.textContent).toContain("Model rate limit exceeded");
    expect(harnessErrorRow?.textContent).not.toContain("未记录输出");

    // Notification row carries its own kind attribute and preview text.
    const notificationRow = container.querySelector<HTMLElement>('li[data-seq="4"]');
    expect(notificationRow?.getAttribute("data-kind")).toBe("notification");
    expect(notificationRow?.textContent).toContain("通知");
    expect(notificationRow?.textContent).toContain("Background worker heartbeat restored");

    const filters = within(screen.getByRole("group", { name: "Filter Activity" }));

    // Errors filter keeps both seq 2 (tool error) and seq 3 (Harness error).
    fireEvent.click(filters.getByRole("button", { name: /^错误/ }));
    expect(Array.from(container.querySelectorAll("li.activity-row"), (el) => el.getAttribute("data-seq"))).toEqual([
      "2",
      "3",
    ]);

    // Messages filter keeps only seq 0.
    fireEvent.click(filters.getByRole("button", { name: "消息" }));
    expect(Array.from(container.querySelectorAll("li.activity-row"), (el) => el.getAttribute("data-seq"))).toEqual([
      "0",
    ]);

    // Notifications filter keeps only seq 4.
    fireEvent.click(filters.getByRole("button", { name: "通知" }));
    expect(Array.from(container.querySelectorAll("li.activity-row"), (el) => el.getAttribute("data-seq"))).toEqual([
      "4",
    ]);
  });

  it("triggers raw archive download and displays archive status notice", () => {
    const task = makeTaskRecord("task-archive", {
      status: "finished",
      activityCount: 1,
    });
    const onDownloadArchive = vi.fn();
    render(
      <ActivityTabView
        task={task}
        activity={makeActivityState([allKinds[0]])}
        onCopyText={vi.fn()}
        onDownloadArchive={onDownloadArchive}
        archiveNotice="暂无可用原始日志归档（尚未上传完成或已过期）。"
        hideTelemetry
      />,
    );

    const button = screen.getByRole("button", { name: /原始日志/ });
    fireEvent.click(button);
    expect(onDownloadArchive).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status").textContent).toContain("暂无可用原始日志归档");
  });

  it("formats raw archive filename with myrlet, workerId, taskId, harnessKind, and timestamp", () => {
    const task = makeTaskRecord("task_01abc", {
      claimedWorkerId: "wkr_01xyz",
      executorKind: "codex",
    });
    const fixedMs = Date.UTC(2026, 11, 5, 4, 22, 30);
    expect(archiveDownloadFilename(task, fixedMs)).toBe(
      "myrlet-wkr_01xyz-task_01abc-codex-20261205T042230Z.jsonl",
    );
  });
});

describe("ActivityTabView focus idempotency", () => {
  const items: readonly ActivityItem[] = [
    { seq: 0, kind: "message", text: "start" },
    {
      seq: 1,
      kind: "toolCall",
      name: "Bash",
      input: JSON.stringify({ command: "cargo test" }),
      output: "ok",
      isError: false,
      status: "completed",
    },
  ];

  function expandState(container: HTMLElement): string | null {
    return (
      container.querySelector('[data-seq="1"] button[aria-expanded]')?.getAttribute(
        "aria-expanded",
      ) ?? null
    );
  }

  it("keeps a focused row open and does not re-scroll when the timeline is re-read", async () => {
    Element.prototype.scrollIntoView = vi.fn();
    const scroll = Element.prototype.scrollIntoView as unknown as ReturnType<typeof vi.fn>;
    const task = makeTaskRecord("task-focus", { activityCount: 2 });

    const view = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(items)}
        onCopyText={vi.fn()}
        focusSeq={1}
        hideTelemetry
      />,
    );

    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 200));
    });
    expect(expandState(view.container)).toBe("true");
    const scrollsAfterFocus = scroll.mock.calls.length;
    expect(scrollsAfterFocus).toBeGreaterThan(0);

    // A hint-driven refresh replaces the items array; the same focus target
    // must stay open and must not scroll the reader again.
    view.rerender(
      <ActivityTabView
        task={task}
        activity={makeActivityState([...items])}
        onCopyText={vi.fn()}
        focusSeq={1}
        hideTelemetry
      />,
    );
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 60));
    });

    expect(expandState(view.container)).toBe("true");
    expect(scroll.mock.calls.length).toBe(scrollsAfterFocus);
  });
});
