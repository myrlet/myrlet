import { cleanup, render, screen, within } from "@testing-library/react";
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
  it("keeps Task ID copy, JSON, Focus Reader and close in one utility row", () => {
    const { container } = renderHeader();

    const utility = screen.getByRole("group", { name: "Task detail tools" });
    expect(within(utility).getAllByRole("button").map((button) => button.getAttribute("aria-label") ?? button.textContent)).toEqual([
      "Copy Task ID",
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

  it("wraps metadata as tags without separator dots", () => {
    const { container } = renderHeader();

    const metadata = container.querySelector<HTMLElement>('[aria-label="Task metadata"]');
    expect(metadata).not.toBeNull();
    const tags = Array.from(metadata?.querySelectorAll<HTMLElement>(".detail-meta-tag") ?? []);
    expect(tags.length).toBeGreaterThanOrEqual(4);
    expect(tags.map((tag) => tag.textContent?.trim()).join(" ")).toContain("space-alpha");
    expect(tags.map((tag) => tag.textContent?.trim()).join(" ")).toContain("Claude");
    for (const tag of tags) {
      expect(tag.textContent?.trim().startsWith("·")).toBe(false);
    }
    expect(metadata?.textContent).not.toContain("·");
  });
});
