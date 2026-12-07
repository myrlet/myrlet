import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../../api/client";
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
  it("prioritizes Execution Plan while running with no deliverables, and Deliverables once terminal", () => {
    const task = makeTaskRecord("stable-order");
    const view = renderPanel(task);
    for (const status of ["held", "queued", "dispatched"] as const) {
      view.refresh({ ...task, status });
      const plan = screen.getByRole("region", { name: "Execution plan" });
      expect(plan.nextElementSibling).toBe(screen.getByRole("region", { name: "Deliverables" }));
    }
    for (const status of ["finished", "cancelled"] as const) {
      view.refresh({ ...task, status });
      const deliverables = screen.getByRole("region", { name: "Deliverables" });
      expect(deliverables.nextElementSibling).toBe(screen.getByRole("region", { name: "Execution plan" }));
    }
  });

  it("shows the Summary and opens the complete Result on demand", () => {
    const task = makeTaskRecord("finished", {
      status: "finished",
      deliverable: {
        summary: "Assistant's last message",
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
    expect(screen.queryByRole("heading", { name: "Execution Summary" })).toBeNull();
    expect(screen.queryByText("Private report heading")).toBeNull();
    const resources = screen.getByText("Deliverables");
    const plan = screen.getByText("Execution plan");
    expect(resources.compareDocumentPosition(plan) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "View result" })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "View result" }));
    expect(view.onOpenReport).toHaveBeenCalledWith(
      task.deliverable.result?.markdown,
      2100,
    );
    view.refresh({ ...task, deliverable: { ...task.deliverable, result: null } });
    expect(screen.queryByRole("button", { name: "View result" })).toBeNull();
    expect(screen.getByText("Assistant's last message")).toBeTruthy();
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
    expect(screen.getAllByText("Waiting for a Worker to claim").length).toBeGreaterThan(0);
    expect(screen.getByText("None yet")).toBeTruthy();
    expect(screen.queryByRole("progressbar")).toBeNull();
    view.refresh({
      ...task,
      deliverable: {
        ...task.deliverable,
        result: { markdown: "# Report without links", sha256: "a".repeat(64), recordedAtMs: 1 },
      },
    });
    expect(screen.getAllByRole("button", { name: "View result" })).toHaveLength(1);
    expect(screen.queryByText("None yet")).toBeNull();
    expect(screen.queryByText("Report without links")).toBeNull();
  });

  it("distinguishes uncertain execution from a confirmed cancellation", () => {
    const task = makeTaskRecord("uncertain", {
      status: "cancelled",
      cancelState: "uncertain",
      cancelReason: "Worker did not report a process outcome.",
    });
    const view = renderPanel(task);
    expect(view.container.textContent).toContain("Result unconfirmed");
    expect(view.container.querySelector(".exec-summary-status")?.getAttribute("data-tone")).toBe("warn");
    expect(view.container.textContent).toContain("Worker did not report a process outcome.");
  });

  it("shows live control only for a dispatched interactive Task", () => {
    const claude = makeTaskRecord("live", {
      status: "dispatched",
      claimedWorkerId: "worker-a",
      executorKind: "claude",
      run: {
        executorKind: "claude",
        model: null,
        sessionId: null,
        startedAtMs: 1_000,
        endedAtMs: null,
        usage: null,
      },
    });
    const client = {
      getTaskControl: vi.fn(() => new Promise(() => undefined)),
      sendTaskControl: vi.fn(),
    } as unknown as HubClient;
    const panel = (record: TaskRecord) => (
      <UnifiedTaskPanel
        task={record}
        progressSummary={null}
        tree={null}
        onOpenReport={vi.fn()}
        activityClient={client}
        clientRef={{ current: client }}
      />
    );
    const view = render(panel(claude));
    const region = screen.getByRole("region", { name: "Live control" });
    expect(region).toBeTruthy();
    expect(screen.getByText("Reading live condition…")).toBeTruthy();

    view.rerender(panel({ ...claude, status: "finished" }));
    expect(screen.queryByRole("region", { name: "Live control" })).toBeNull();

    view.rerender(
      panel({
        ...claude,
        executorKind: "process",
        run: { ...claude.run!, executorKind: "process" },
      }),
    );
    expect(screen.queryByRole("region", { name: "Live control" })).toBeNull();
  });
});
