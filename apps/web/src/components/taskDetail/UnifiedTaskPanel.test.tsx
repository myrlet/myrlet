import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { TaskRecord } from "../../api/types";
import { makeTaskRecord } from "../../test/fixtures";
import { UnifiedTaskPanel } from "./UnifiedTaskPanel";

afterEach(cleanup);

function renderPanel(task: TaskRecord) {
  const onOpenReport = vi.fn();
  const onOpenDetails = vi.fn();
  const panel = (record: TaskRecord) => (
    <UnifiedTaskPanel task={record} progressSummary={null} tree={null}
      onOpenReport={onOpenReport} onOpenDetails={onOpenDetails} />
  );
  const view = render(panel(task));
  return { ...view, onOpenReport, refresh: (record: TaskRecord) => view.rerender(panel(record)) };
}

describe("UnifiedTaskPanel", () => {
  it("keeps Deliverables immediately before Execution Plan across task states", () => {
    const task = makeTaskRecord("stable-order");
    const view = renderPanel(task);
    const deliverables = screen.getByRole("region", { name: "Deliverables" });
    for (const status of ["held", "queued", "dispatched", "finished", "cancelled"] as const) {
      view.refresh({ ...task, status });
      expect(deliverables.nextElementSibling).toBe(screen.getByRole("region", { name: "Execution Plan" }));
    }
  });

  it("opens the complete report on demand without embedding a summary", () => {
    const task = makeTaskRecord("finished", {
      status: "finished", resultRecordedAtMs: 2100,
      resultMarkdown: "# Private report heading\n\nSee [PR #42](https://github.com/acme/repo/pull/42).",
      harnessSummary: "Assistant's last message",
    });
    const view = renderPanel(task);
    expect(screen.queryByRole("heading", { name: "执行摘要" })).toBeNull();
    expect(screen.queryByText("Private report heading")).toBeNull();
    const resources = screen.getByText("Deliverables");
    const plan = screen.getByText("Execution Plan");
    expect(resources.compareDocumentPosition(plan) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "View Result" })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "View Result" }));
    expect(view.onOpenReport).toHaveBeenCalledWith(task.resultMarkdown, 2100);
    view.refresh({ ...task, resultMarkdown: null });
    expect(screen.queryByRole("button", { name: "View Result" })).toBeNull();
    expect(screen.queryByText("Assistant's last message")).toBeNull();
  });

  it("retains manual disclosure through refresh and uses lifecycle defaults on transition", () => {
    const task = makeTaskRecord("changing", { status: "dispatched", progress: [
      {index: 1, title: "Compile", status: "done", estimateMin: 1},
      {index: 2, title: "Review", status: "blocked", estimateMin: 1},
      {index: 3, title: "Publish", status: "pending", estimateMin: 1},
    ] });
    const view = renderPanel(task);
    const disclosure = () => view.container.querySelector<HTMLDetailsElement>(".overview-plan-disclosure")!;
    expect(disclosure().open).toBe(true);
    fireEvent.click(disclosure().querySelector("summary")!);
    view.refresh({ ...task, activityCount: 400 });
    expect(disclosure().open).toBe(false);
    fireEvent.click(disclosure().querySelector("summary")!);
    view.refresh({ ...task, status: "finished" });
    expect(disclosure().open).toBe(false);
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("1");
    fireEvent.click(disclosure().querySelector("summary")!);
    expect(Array.from(view.container.querySelectorAll(".overview-plan-step"), row => row.getAttribute("data-status"))).toEqual(["done", "blocked", "pending"]);
  });
  it("shows waiting and empty states, and exposes a report with no links on its own", () => {
    const task = makeTaskRecord("waiting", { status: "queued" });
    const view = renderPanel(task);
    expect(screen.getByText("等待 Worker 认领")).toBeTruthy();
    expect(screen.getByText("暂无交付物或关联资源。")).toBeTruthy();
    expect(screen.queryByRole("progressbar")).toBeNull();
    view.refresh({ ...task, resultMarkdown: "# Report without links" });
    expect(screen.getAllByRole("button", { name: "View Result" })).toHaveLength(1);
    expect(screen.queryByText("暂无交付物或关联资源。")).toBeNull();
    expect(screen.queryByText("Report without links")).toBeNull();
  });

  it("distinguishes uncertain execution from a confirmed cancellation", () => {
    const task = makeTaskRecord("uncertain", {
      status: "cancelled",
      cancelState: "uncertain",
      cancelReason: "Worker did not report a process outcome.",
    });
    const view = renderPanel(task);
    expect(view.container.textContent).toContain("执行结果未确认");
    expect(view.container.querySelector(".task-runtime-outcome")?.getAttribute("data-tone")).toBeNull();
    expect(view.container.textContent).toContain("Worker did not report a process outcome.");
  });
});
