import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeTaskRecord } from "../../test/fixtures";
import { LoadedDetailHeader } from "./DetailHeader";

afterEach(cleanup);

function renderHeader(expanded = false) {
  const base = makeTaskRecord("task_header_wrap", {
    status: "finished",
    updatedAtMs: Date.UTC(2026, 11, 5, 4, 22, 30),
  });
  const task = makeTaskRecord("task_header_wrap", {
    status: "finished",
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
  it("keeps Task ID copy, lifecycle CLI, JSON, Focus Reader and close in one utility row", () => {
    const { container } = renderHeader();

    const utility = screen.getByRole("group", { name: "Task detail tools" });
    expect(within(utility).getAllByRole("button").map((button) => button.getAttribute("aria-label") ?? button.textContent)).toEqual([
      "Copy Task ID",
      "Lifecycle CLI shortcuts",
      "Show Task JSON",
      "Expand to Focus Reader",
      "Close task detail",
    ]);

    // The close control lives once, inside that row.
    expect(screen.getAllByRole("button", { name: "Close task detail" })).toHaveLength(1);
    expect(container.querySelector(".detail-utility-row")?.textContent).toContain("task_heade");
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

  it("copies a lifecycle command without executing any Task mutation", () => {
    const onCopyText = vi.fn();
    const task = makeTaskRecord("draft_header", { status: "draft" });
    render(
      <LoadedDetailHeader
        task={task}
        tree={null}
        loading={false}
        copyId={vi.fn()}
        onCopyText={onCopyText}
        onSelectTask={vi.fn()}
        onClose={vi.fn()}
        jsonMode={false}
        onToggleJson={vi.fn()}
        expanded={false}
        onToggleExpanded={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByLabelText("Lifecycle CLI shortcuts"));
    fireEvent.click(screen.getByRole("menuitem", { name: /Trigger draft/ }));
    expect(onCopyText).toHaveBeenCalledWith(
      "CLI Trigger draft",
      `myrlet trigger '${task.id}'`,
    );
  });

  it("offers no release shortcut for a held Task and states the wait", () => {
    const task = makeTaskRecord("held_header", { status: "held" });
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

    fireEvent.click(screen.getByLabelText("Lifecycle CLI shortcuts"));
    expect(screen.getByRole("note").textContent).toContain("waits on its dependencies");
    expect(screen.queryByRole("menuitem", { name: /Trigger/ })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: /Retry/ })).toBeNull();
    expect(screen.getByRole("menuitem", { name: /Cancel Task/ })).toBeTruthy();
  });
});
