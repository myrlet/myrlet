/**
 * UI-05: the Overview subtask summary and the fallback facts panel.
 *
 * `subtree` includes the Task itself, so a queued parent must not report its own
 * state as an unfinished descendant. A Task with no descendants must still show
 * its source facts instead of an empty subtask slot.
 */

import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeTaskRecord, makeTree } from "../../test/fixtures";
import { OverviewView } from "./OverviewView";

afterEach(cleanup);

const NOOP = (): void => undefined;

function renderOverview(task: ReturnType<typeof makeTaskRecord>, tree = makeTree(task.rootTaskId, [task])) {
  return render(
    <OverviewView
      task={task}
      progressSummary={null}
      tree={tree}
      onCopyText={NOOP}
      onOpenReport={NOOP}
    />,
  );
}

describe("OverviewView subtask counts", () => {
  it("shows descendant waiting counts without the parent's own bucket", () => {
    const parent = makeTaskRecord("task-parent", {
      status: "queued",
      subtree: { total: 2, held: 0, queued: 2, dispatched: 0, finished: 0, cancelled: 0 },
    });
    const child = makeTaskRecord("task-child", {
      status: "queued",
      task: { ...parent.task, parentTaskId: parent.id, title: "Child" },
    });
    const { container } = renderOverview(parent, makeTree(parent.rootTaskId, [parent, child]));

    const section = container.querySelector(".overview-subtasks");
    expect(section).not.toBeNull();
    expect(section?.textContent).toContain("等待 1");
    expect(section?.textContent).toContain("子树中仍有 1 条未结束任务");
  });

  it("shows the source facts for a dispatched leaf instead of an empty subtask area", () => {
    const leaf = makeTaskRecord("task-leaf", {
      status: "dispatched",
      subtree: { total: 1, held: 0, queued: 0, dispatched: 1, finished: 0, cancelled: 0 },
    });
    renderOverview(leaf);

    expect(screen.getByLabelText("Current facts by source")).toBeTruthy();
  });
});

describe("OverviewView lead fact", () => {
  it("leads with the actual Result excerpt and opens the full report", () => {
    const task = makeTaskRecord("task-finished", {
      status: "finished",
      finishedAtMs: 1_700_000_100_000,
      resultMarkdown: "# Summary\n\nImplemented the requested change.",
      resultSha256: "abc",
      resultRecordedAtMs: 1_700_000_050_000,
      activityCount: 2,
    });
    const onOpenReport = vi.fn();
    const onOpenActivity = vi.fn();
    render(
      <OverviewView
        task={task}
        progressSummary={null}
        tree={makeTree(task.rootTaskId, [task])}
        onCopyText={NOOP}
        onOpenReport={onOpenReport}
        onOpenActivity={onOpenActivity}
      />,
    );

    const lead = screen.getByLabelText("Task lead fact");
    expect(lead.textContent).toContain("HARNESS RESULT");
    expect(lead.textContent).toContain("Implemented the requested change.");
    expect(lead.textContent).toContain("记录于");
    expect(screen.getAllByText("Implemented the requested change.")).toHaveLength(1);

    fireEvent.click(within(lead).getByRole("button", { name: /阅读完整结果/ }));
    expect(onOpenReport).toHaveBeenCalledWith(
      task.resultMarkdown,
      task.resultRecordedAtMs,
    );

    fireEvent.click(within(lead).getByRole("button", { name: /Activity/ }));
    expect(onOpenActivity).toHaveBeenCalledTimes(1);
  });

  it("states a missing Result honestly instead of inferring an outcome", () => {
    const task = makeTaskRecord("task-finished-empty", {
      status: "finished",
      finishedAtMs: 1_700_000_100_000,
    });
    renderOverview(task);

    const lead = screen.getByLabelText("Task lead fact");
    expect(lead.textContent).toContain("已结束");
    expect(lead.textContent).toContain("未记录 Result");
    expect(lead.textContent ?? "").not.toMatch(/success|failed|completed/i);
  });
});
