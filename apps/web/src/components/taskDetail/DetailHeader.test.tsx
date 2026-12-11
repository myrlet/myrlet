import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { TaskStatus } from "../../api/types";
import { makeTaskRecord } from "../../test/fixtures";
import { LoadedDetailHeader, PendingDetailHeader } from "./DetailHeader";

afterEach(cleanup);

function renderHeader(expanded = false, status: TaskStatus = "finished") {
  const base = makeTaskRecord("task_header_wrap", {
    status,
    updatedAtMs: Date.UTC(2026, 11, 5, 4, 22, 30),
  });
  const task = makeTaskRecord("task_header_wrap", {
    status,
    updatedAtMs: Date.UTC(2026, 11, 5, 4, 22, 30),
    task: {
      ...base.task,
      title: "Wrap the workbench metadata without orphan separators",
      spaceId: "space-alpha",
    },
    executorKind: "claude",
    run: {
      executorKind: "claude",
      model: null,
      sessionId: null,
      startedAtMs: 1_000,
      endedAtMs: 2_000,
      usage: null,
    },
  });
  return render(
    <LoadedDetailHeader
      task={task}
      tree={null}
      loading={false}
      copyId={vi.fn()}
      onCopyText={vi.fn()}
      onSelectTask={vi.fn()}
      onClose={vi.fn()}
      jsonMode={false}
      onToggleJson={vi.fn()}
      expanded={expanded}
      onToggleExpanded={vi.fn()}
    />,
  );
}

describe("LoadedDetailHeader", () => {
  it("pins JSON, Focus Reader and close to the top-right and keeps copy ID with actions", () => {
    const { container } = renderHeader();

    const tools = screen.getByRole("group", { name: "Task view controls" });
    expect(within(tools).getAllByRole("button").map((button) => button.getAttribute("aria-label") ?? button.textContent)).toEqual([
      "Show Task JSON",
      "Expand to Focus Reader",
      "Close task detail",
    ]);

    const utility = screen.getByRole("group", { name: "Task detail tools" });
    expect(within(utility).getAllByRole("button").map((button) => button.getAttribute("aria-label") ?? button.textContent)).toEqual([
      "Copy Task ID",
      "Retry",
    ]);

    // The close control lives once, pinned in the top-right tools.
    expect(screen.getAllByRole("button", { name: "Close task detail" })).toHaveLength(1);
    expect(container.querySelector(".detail-header-tools")?.contains(tools)).toBe(true);
    expect(container.querySelector(".detail-utility-row")?.textContent).toContain("task_heade");
  });

  it.each([
    ["draft", "Dispatch", "Delete"], ["held", "Release", "Cancel"],
    ["queued", "Cancel", null], ["dispatched", "Cancel", null], ["finished", "Retry", null],
  ] as const)("explains unavailable web actions for %s", (status, primary, secondary) => {
    renderHeader(false, status);
    expect(screen.getByRole("button", { name: primary }).getAttribute("aria-disabled")).toBe("true");
    if (secondary) {
      fireEvent.click(screen.getByRole("button", { name: "More Task actions" }));
      expect(screen.getByRole("menuitem", { name: secondary }).getAttribute("aria-disabled")).toBe("true");
    }
  });

  it("describes archive cleanup as an eligibility rule the Hub does not observe", () => {
    const task = makeTaskRecord("task_archived", {
      status: "finished",
      archivedAtMs: Date.UTC(2026, 11, 1),
    });
    render(
      <LoadedDetailHeader
        task={task}
        tree={null}
        loading={false}
        copyId={vi.fn()}
        onCopyText={vi.fn()}
        onSelectTask={vi.fn()}
        onClose={vi.fn()}
        jsonMode={false}
        onToggleJson={vi.fn()}
        expanded={false}
        onToggleExpanded={vi.fn()}
      />,
    );

    const title =
      screen.getByText("Archived").closest(".detail-archived-badge")?.getAttribute("title") ?? "";
    expect(title).toContain("may prune");
    expect(title).toContain("72h");
    expect(title).toContain("not observed");
    expect(title).not.toContain("cleans up");
  });

  it("shows status, executor and an unbroken time group", () => {
    const { container } = renderHeader();
    const metadata = container.querySelector('[aria-label="Task metadata"]')!;
    expect(metadata.querySelector('[title="Executor"]')?.textContent).toContain("Claude");
    expect(metadata.children).toHaveLength(3);
    expect(metadata.textContent).not.toContain("space-alpha");
    expect(metadata.querySelector(".detail-header-time")).not.toBeNull();
  });

  it("keeps the same top-right controls while the Task record is pending", () => {
    render(
      <PendingDetailHeader
        title="Loading Task"
        status="queued"
        taskId="task_pending_header_001"
        loading
        onClose={vi.fn()}
        expanded={false}
        onToggleExpanded={vi.fn()}
      />,
    );
    const tools = screen.getByRole("group", { name: "Task view controls" });
    const buttons = within(tools).getAllByRole("button");
    expect(buttons.map((button) => button.getAttribute("aria-label") ?? button.textContent)).toEqual([
      "JSON",
      "Expand to Focus Reader",
      "Close task detail",
    ]);
    const json = within(tools).getByRole("button", { name: "JSON" });
    expect(json.getAttribute("aria-disabled")).toBe("true");
    expect(json.getAttribute("aria-description")).toContain("once the Task record loads");
    expect(screen.getByText("task_pendi…_001")).toBeTruthy();
  });

  it("styles lifecycle controls by meaning while keeping them read-only", () => {
    const { rerender } = renderHeader(false, "draft");
    expect(screen.getByRole("button", { name: "Dispatch" }).className).toContain("task-action-primary");
    rerender(
      <LoadedDetailHeader
        task={makeTaskRecord("task_header_wrap", { status: "held" })}
        tree={null}
        loading={false}
        copyId={vi.fn()}
        onCopyText={vi.fn()}
        onSelectTask={vi.fn()}
        onClose={vi.fn()}
        jsonMode={false}
        onToggleJson={vi.fn()}
        expanded={false}
        onToggleExpanded={vi.fn()}
      />,
    );
    expect(screen.getByRole("button", { name: "Release" }).className).toContain("task-action-primary");
    rerender(
      <LoadedDetailHeader
        task={makeTaskRecord("task_header_wrap", { status: "finished" })}
        tree={null}
        loading={false}
        copyId={vi.fn()}
        onCopyText={vi.fn()}
        onSelectTask={vi.fn()}
        onClose={vi.fn()}
        jsonMode={false}
        onToggleJson={vi.fn()}
        expanded={false}
        onToggleExpanded={vi.fn()}
      />,
    );
    const retry = screen.getByRole("button", { name: "Retry" });
    expect(retry.className).toContain("task-action-outline");
    expect(retry.getAttribute("aria-disabled")).toBe("true");
    expect(retry.getAttribute("aria-description")).toContain("read-only");
  });

});
