import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ActivityItem, RoundSummary } from "../../api/types";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { ActivityUiCacheProvider } from "../../state/ActivityUiCacheContext";
import { emptyRoundStats, makeTaskRecord } from "../../test/fixtures";
import { archiveDownloadFilename } from "./activityFacts";
import { TaskActions } from "./TaskActions";
import { HubApiError } from "../../api/http";
import type { HubClient } from "../../api/client";
import { useLayoutEffect, useRef } from "react";
import { ActivityTabView as Timeline, type ActivityTabViewProps } from "./ActivityTabView";

// Existing native log, pagination and scroll tests exercise the full All view.
function ActivityTabView(props: ActivityTabViewProps) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!props.initialFilter) ref.current?.querySelector<HTMLButtonElement>('[data-filter="all"]')?.click();
  }, []);
  return <div ref={ref}><Timeline {...props} /></div>;
}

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

/**
 * One item per Activity kind, exercising every typed payload the UI must render. `seq` has gaps
 * (3 and 8) exactly as the Hub may serve them.
 */
const allKinds: readonly ActivityItem[] = [
  {
    seq: 0,
    kind: "message",
    data: { role: "assistant", status: "completed", text: "Planning the patch" },
  },
  {
    seq: 1,
    kind: "toolCall",
    data: {
      status: "completed",
      name: "Bash",
      input: { command: "cargo test" },
      output: "test failed: exit 101",
      isError: true,
      durationMs: 5300,
    },
    sourceId: "toolu_01",
    parentSeq: 0,
  },
  {
    seq: 2,
    kind: "error",
    data: { text: "Model rate limit exceeded\nRetry after 30s", code: "overloaded_error" },
  },
  {
    seq: 4,
    kind: "notification",
    data: {
      text: "Published code change",
      provider: "github",
      identifier: "pr-1",
      url: "https://example.com/pr/1",
    },
  },
  {
    seq: 5,
    kind: "reasoning",
    data: { status: "completed", durationMs: 1200 },
  },
  {
    seq: 6,
    kind: "backgroundTask",
    data: { taskId: "task-1", status: "running", description: "Building" },
  },
  {
    seq: 7,
    kind: "lifecycle",
    data: { scope: "session", phase: "start" },
  },
  {
    seq: 9,
    kind: "unknown",
    sourceType: "new_event",
    data: { count: 2 },
  },
  {
    seq: 10,
    kind: "omitted",
    data: { omittedBytes: 3000000 },
  },
];

describe("ActivityTabView typed-kind support and raw archive download", () => {
  it("shows a single loading, empty or error message before a Task has a run", () => {
    const task = makeTaskRecord("draft-empty", { status: "draft", activityCount: 0 });
    const state = makeActivityState([]);
    const timeline = (activity: typeof state) => (
      <ActivityTabView task={task} activity={activity} onCopyText={vi.fn()} />
    );
    const view = render(timeline({ ...state, awaitingFirstPage: true }));
    expect(screen.getByRole("status").textContent).toBe("Loading Activity…");
    expect(screen.queryByText(/No Activity captured|No claim or run/)).toBeNull();
    view.rerender(timeline(state));
    expect(screen.getByRole("status").textContent).toBe("No Activity captured yet.");
    expect(screen.queryByRole("button", { name: "Search Activity" })).toBeNull();
    view.rerender(timeline({ ...state, error: "Timeline read failed" }));
    expect(screen.getByRole("alert").textContent).toContain("Timeline read failed");
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("renders every Activity kind, counts Harness and tool errors, and filters the shared buckets", () => {
    const task = makeTaskRecord("task-kinds", {
      status: "finished",
      activityCount: allKinds.length,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />,
    );

    // Only phones without a tab count display the unfiltered total here.
    expect(container.querySelector(".activity-count")?.getAttribute("data-redundant")).toBe("true");
    expect(container.querySelector(".activity-count")?.textContent).toBe(`${allKinds.length} events`);
    expect(
      within(screen.getByRole("group", { name: "Filter Activity" })).getByRole("button", { name: /^Errors/ })
        .textContent,
    ).toContain("2");

    for (const item of allKinds) {
      const row = container.querySelector<HTMLElement>(`li[data-seq="${item.seq}"]`);
      expect(row, `row for seq ${item.seq}`).not.toBeNull();
      expect(row?.getAttribute("data-kind")).toBe(item.kind);
    }

    const filters = within(screen.getByRole("group", { name: "Filter Activity" }));
    const shownSeqs = (): string[] =>
      Array.from(
        container.querySelectorAll("li.activity-row"),
        (element) => element.getAttribute("data-seq") ?? "",
      );

    // Sparse seq stays in the served order; no row is invented for a gap.
    expect(shownSeqs()).toEqual(["0", "1", "2", "4", "5", "6", "7", "9", "10"]);

    // Collapsed Harness error row shows the first line of its text, not a generic missing-output note.
    const harnessErrorRow = container.querySelector<HTMLElement>('li[data-seq="2"]');
    expect(harnessErrorRow?.getAttribute("data-error")).toBe("true");
    expect(harnessErrorRow?.textContent).toContain("Harness error");
    expect(harnessErrorRow?.textContent).toContain("Model rate limit exceeded");
    expect(harnessErrorRow?.textContent).not.toContain("Output not recorded");

    // A reported tool error stays on its tool call row.
    const toolRow = container.querySelector<HTMLElement>('li[data-seq="1"]');
    expect(toolRow?.getAttribute("data-error")).toBe("true");
    expect(toolRow?.textContent).toContain("Tool reported error");

    // Errors keeps the failed tool call and the Harness error.
    fireEvent.click(filters.getByRole("button", { name: /^Errors/ }));
    expect(filters.getByRole("button", { name: /^All\b/ }).getAttribute("aria-pressed")).toBe("false");
    expect(filters.getAllByRole("button", { pressed: true })).toEqual([
      filters.getByRole("button", { name: /^Errors/ }),
    ]);
    expect(shownSeqs()).toEqual(["1", "2"]);
    // The count is the actual filtered rows over the full captured total.
    expect(container.querySelector(".activity-count")?.textContent).toBe(`2/${allKinds.length}`);
    expect(container.querySelector(".activity-count")?.getAttribute("data-redundant")).toBe("true");

    // Keep notices and active background work alongside messages and errors.
    fireEvent.click(filters.getByRole("button", { name: "Key Milestones" }));
    expect(shownSeqs()).toEqual(["0", "1", "2", "4", "6"]);

    // The compact toolbar always exposes the raw stream.
    const filterNames = within(screen.getByRole("group", { name: "Filter Activity" }))
      .getAllByRole("button")
      .map((button) => button.textContent?.replace(/\d+/g, "").trim());
    expect(filterNames).toEqual(["Key Milestones", "Errors", "Edits", "All"]);
    expect(filters.queryByRole("button", { name: "Notifications" })).toBeNull();
  });

  it("renders a tool call generically from its native name, input, output and duration", () => {
    const task = makeTaskRecord("task-tool", { status: "finished", activityCount: allKinds.length });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />,
    );
    const row = container.querySelector<HTMLElement>('li[data-seq="1"]') as HTMLElement;
    // Collapsed: the native name and a one-line input preview, plus the reported duration.
    expect(row.querySelector(".log-tool")?.textContent).toBe("Bash");
    expect(row.querySelector(".log-summary")?.textContent).toBe("cargo test");
    expect(row.querySelector(".log-kind svg")).not.toBeNull();
    expect(row.querySelector(".activity-toggle")?.getAttribute("aria-label")).toContain("Tool reported error");
    expect(row.querySelector(".activity-duration-badge")?.textContent).toBe("5.3s");
    expect(row.querySelector(".activity-exit-badge")).toBeNull();

    fireEvent.click(within(row).getByRole("button", { name: /expand/ }));
    const values = Array.from(row.querySelectorAll(".activity-io-value"), (element) => element.textContent);
    expect(values).toEqual(["test failed: exit 101", "cargo test"]);
    expect(row.textContent).toContain("Bash");
  });

  it("draws reported durations on one shared scale per Round and leaves unknown durations unmarked", () => {
    const task = makeTaskRecord("duration-scale", {
      status: "running",
      activityCount: 4,
      rounds: emptyRoundStats({ current: 2, observed: 2, settled: 1 }),
    });
    const items: ActivityItem[] = [
      { seq: 1, kind: "toolCall", roundNumber: 1, data: { name: "Bash", status: "completed", durationMs: 25 } },
      { seq: 2, kind: "toolCall", roundNumber: 1, data: { name: "Edit", status: "completed", durationMs: 75 } },
      { seq: 3, kind: "reasoning", roundNumber: 1, data: { status: "completed" } },
      { seq: 4, kind: "toolCall", roundNumber: 2, data: { name: "Bash", status: "running", durationMs: 50 } },
    ];
    const rounds: RoundSummary[] = [
      { taskId: task.id, number: 1, startedAtMs: 0, endedAtMs: 1000, reason: "idle",
        requestId: null, usage: null, completedSteps: 0, knownSteps: 0, hasResult: false },
      { taskId: task.id, number: 2, startedAtMs: 1000, endedAtMs: null, reason: null,
        requestId: null, usage: null, completedSteps: 0, knownSteps: 0, hasResult: false },
    ];
    const view = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} rounds={rounds}
        initialFilter="all" onCopyText={vi.fn()} />,
    );
    const row = (seq: number) => view.container.querySelector<HTMLElement>(`li[data-seq="${seq}"]`)!;
    expect(row(1).querySelector<HTMLElement>(".activity-duration-track > i")?.style.width).toBe("2.5%");
    expect(row(2).querySelector<HTMLElement>(".activity-duration-track > i")?.style.width).toBe("7.5%");
    expect(row(3).querySelector(".activity-duration-track")).toBeNull();
    expect(row(4).querySelector<HTMLElement>(".activity-duration-track > i")?.style.width).toBe("100%");
    expect(row(1).querySelector(".activity-duration-badge")?.textContent).toBe("25ms");
    expect(row(4).querySelector(".activity-duration-badge")?.textContent).toBe("50ms");
    expect(row(1).querySelector(".activity-toggle")?.getAttribute("aria-label")).toContain("25ms");
  });

  it("totals a folded tool batch only when every member reported a duration", () => {
    const timed: ActivityItem[] = [
      { seq: 1, kind: "toolCall", data: { name: "Read", status: "completed", durationMs: 20 } },
      { seq: 2, kind: "toolCall", data: { name: "Read", status: "completed", durationMs: 30 } },
    ];
    const view = render(
      <ActivityTabView task={makeTaskRecord("batch-duration", { activityCount: 2 })}
        activity={makeActivityState(timed)} onCopyText={vi.fn()} />,
    );
    expect(view.container.querySelector(".tool-batch .activity-duration-track > i")?.getAttribute("style"))
      .toContain("width: 100%");
    expect(view.container.querySelector(".tool-batch .activity-duration-badge")?.textContent).toBe("50ms");
    view.unmount();

    const incomplete: ActivityItem[] = [
      timed[0],
      { seq: 2, kind: "toolCall", data: { name: "Read", status: "completed" } },
    ];
    render(
      <ActivityTabView task={makeTaskRecord("batch-unknown", { activityCount: 2 })}
        activity={makeActivityState(incomplete)} onCopyText={vi.fn()} />,
    );
    expect(document.querySelector(".tool-batch .activity-duration-track")).toBeNull();
    expect(document.querySelector(".tool-batch .activity-duration-badge")).toBeNull();
  });

  it("renders an oversized item as its own omitted kind and points to the archive", () => {
    const task = makeTaskRecord("task-omitted", { status: "finished", activityCount: allKinds.length });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />,
    );
    const row = container.querySelector<HTMLElement>('li[data-seq="10"]') as HTMLElement;
    expect(row.getAttribute("data-kind")).toBe("omitted");
    expect(row.getAttribute("data-error")).toBeNull();
    expect(row.querySelector(".log-summary")?.textContent).toBe("Content omitted: 3000000 bytes");

    fireEvent.click(within(row).getByRole("button", { name: /expand/ }));
    expect(row.textContent).toContain("did not upload its content (3000000 bytes)");
    expect(row.textContent).toContain("archive");
  });

  it("opens the full-width search field from the compact search icon", () => {
    const task = makeTaskRecord("task-search-open", {
      status: "finished",
      activityCount: allKinds.length,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />,
    );

    expect(screen.queryByRole("searchbox", { name: "Search Activity" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    expect(document.activeElement).toBe(search);
    expect(search.closest(".activity-search-full")).not.toBeNull();

    fireEvent.change(search, { target: { value: "cargo" } });
    expect(
      Array.from(
        container.querySelectorAll("li.activity-row"),
        (element) => element.getAttribute("data-seq") ?? "",
      ),
    ).toEqual(["1"]);

    fireEvent.click(screen.getByRole("button", { name: "Close search" }));
    expect(screen.queryByRole("searchbox", { name: "Search Activity" })).toBeNull();
    expect(screen.getByRole("button", { name: "Expand all" })).toBeTruthy();
  });

  it("searches typed fields such as tool input, tool output, and background task descriptions", () => {
    const task = makeTaskRecord("task-search", {
      status: "finished",
      activityCount: allKinds.length,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    const shownSeqs = (): string[] =>
      Array.from(
        container.querySelectorAll("li.activity-row"),
        (element) => element.getAttribute("data-seq") ?? "",
      );

    fireEvent.change(search, { target: { value: "cargo" } });
    expect(shownSeqs()).toEqual(["1"]);
    expect(container.querySelector(".activity-count")?.textContent).toBe(`1/${allKinds.length}`);

    fireEvent.change(search, { target: { value: "exit 101" } });
    expect(shownSeqs()).toEqual(["1"]);

    fireEvent.change(search, { target: { value: "Building" } });
    expect(shownSeqs()).toEqual(["6"]);
  });

  it("reports matches across categories and restores search focus when showing them", () => {
    const task = makeTaskRecord("search-category", { activityCount: allKinds.length });
    render(<ActivityTabView task={task} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Edits 0" }));
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const input = screen.getByRole("searchbox");
    fireEvent.change(input, { target: { value: "cargo" } });
    expect(screen.getByRole("button", { name: "Edits 0" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("button", { name: "Errors 1" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Bottom" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show 1 match" }));
    expect(document.activeElement).toBe(input);
    expect(screen.queryByRole("slider")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Close search" }));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Search Activity" }));
  });

  it("groups consecutive reasoning events into a collapsible row while keeping individual items accessible", () => {
    const items: ActivityItem[] = [
      { seq: 0, kind: "reasoning", data: { status: "completed" } },
      { seq: 1, kind: "reasoning", data: { status: "completed" } },
      { seq: 2, kind: "toolCall", data: { status: "completed", name: "Bash", input: { command: "ls" } } },
    ];
    const task = makeTaskRecord("task-reasoning", {
      status: "finished",
      activityCount: 3,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );
    const topLevel = container.querySelectorAll(".activity-list > li");
    expect(topLevel).toHaveLength(2);
    expect(container.querySelector(".activity-reasoning-group")?.textContent).toContain("2 reasoning steps · no summary supplied");
    expect(
      Array.from(container.querySelectorAll<HTMLElement>("li[data-seq]"), (element) =>
        element.getAttribute("data-seq"),
      ),
    ).toEqual(["0", "1", "2"]);
    // A metadata-only reasoning block is still expandable to its explicit no-summary note.
    const row = container.querySelector<HTMLElement>('li[data-seq="0"]');
    expect(row?.textContent).toContain("No summary supplied");
    const toggle = row?.querySelector<HTMLElement>(".activity-toggle");
    expect(toggle).not.toBeNull();
    fireEvent.click(toggle as HTMLElement);
    expect(row?.textContent).toContain("No reasoning text or provider display summary was supplied");
  });

  it("preserves nonempty reasoning rows and full chronology between empty groups", () => {
    const items: ActivityItem[] = [
      { seq: 0, kind: "reasoning", data: { status: "completed" } },
      { seq: 1, kind: "reasoning", data: { status: "completed" } },
      { seq: 2, kind: "reasoning", data: { status: "completed", text: "KEEP-ME" } },
      { seq: 3, kind: "reasoning", data: { status: "completed" } },
      { seq: 4, kind: "toolCall", data: { status: "completed", name: "Read", output: "ok" } },
      { seq: 5, kind: "reasoning", data: { status: "completed" } },
      { seq: 6, kind: "reasoning", data: { status: "completed" } },
    ];
    const task = makeTaskRecord("task-reasoning-empty-groups", {
      status: "finished",
      activityCount: items.length,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );

    // Two empty groups (0–1, 5–6); the nonempty and single-empty rows stay flat.
    expect(container.querySelectorAll(".activity-reasoning-group")).toHaveLength(2);
    const nonempty = container.querySelector<HTMLElement>('li[data-seq="2"]');
    expect(nonempty?.closest(".activity-reasoning-group")).toBeNull();
    expect(nonempty?.textContent).toContain("KEEP-ME");

    // Reading order is still the original seq order.
    expect(
      Array.from(container.querySelectorAll<HTMLElement>("li[data-seq]"), (element) =>
        element.getAttribute("data-seq"),
      ),
    ).toEqual(["0", "1", "2", "3", "4", "5", "6"]);
  });

  it("keeps jumps and bulk actions in the sticky bar", () => {
    const task = makeTaskRecord("task-icon-actions", { status: "finished", activityCount: allKinds.length });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />,
    );
    expect(screen.getByRole("button", { name: "Top" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Bottom" })).toBeTruthy();
    const toggle = screen.getByRole("button", { name: "Expand all" });
    for (const action of ["Expand all", "Collapse all"]) {
      expect(screen.getAllByRole("button", { name: /^(Expand|Collapse) all$/ })).toHaveLength(1);
      expect(toggle.getAttribute("aria-label")).toBe(action);
      fireEvent.click(toggle);
      expect(container.querySelectorAll(".activity-toggle[aria-expanded=true]").length > 0).toBe(
        action === "Expand all",
      );
    }
  });

  it("distinguishes supplied, metadata-only, and raw-only reasoning summaries", () => {
    const items: ActivityItem[] = [
      {
        seq: 0,
        kind: "reasoning",
        data: { status: "completed", displaySummary: "Inspecting the configuration" },
      },
      {
        seq: 1,
        kind: "reasoning",
        data: { status: "completed", durationMs: 1200, estimatedTokens: 40 },
      },
      { seq: 2, kind: "reasoning", data: { status: "completed" } },
      { seq: 3, kind: "toolCall", data: { status: "completed", name: "Bash", input: { command: "ls" } } },
    ];
    const task = makeTaskRecord("task-reasoning-forms", {
      status: "finished",
      activityCount: 4,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );

    // Only the two consecutive empty blocks collapse; the supplied summary
    // keeps its own row and all three observations remain in order.
    expect(container.querySelector(".activity-reasoning-group")?.textContent).toContain("2 reasoning steps · no summary supplied");
    expect(container.querySelectorAll(".activity-reasoning-group")).toHaveLength(1);

    const supplied = container.querySelector<HTMLElement>('li[data-seq="0"]');
    expect(supplied?.closest(".activity-reasoning-group")).toBeNull();
    expect(supplied?.textContent).toContain("Inspecting the configuration");
    expect(supplied?.textContent).not.toContain("No summary supplied");

    const metadataOnly = container.querySelector<HTMLElement>('li[data-seq="1"]');
    expect(metadataOnly?.textContent).toContain("No summary supplied · ~40 tokens");

    const rawOnly = container.querySelector<HTMLElement>('li[data-seq="2"]');
    expect(rawOnly?.textContent).toContain("No summary supplied");

    // The supplied display text survives expansion as readable body text.
    fireEvent.click(supplied?.querySelector(".activity-toggle") as Element);
    expect(supplied?.querySelector(".activity-reasoning-summary")?.textContent).toBe(
      "Inspecting the configuration",
    );

    // The metadata-only block keeps its observations and states the absence explicitly.
    fireEvent.click(metadataOnly?.querySelector(".activity-toggle") as Element);
    expect(metadataOnly?.textContent).toContain("1.2s");
    expect(metadataOnly?.querySelectorAll(".activity-duration-badge")).toHaveLength(1);
    expect(metadataOnly?.querySelector(".activity-meta-line")?.textContent).not.toContain("1.2s");
    expect(metadataOnly?.textContent).toContain("~40 tokens");
    expect(metadataOnly?.textContent).toContain("No reasoning text or provider display summary was supplied");

    fireEvent.click(rawOnly?.querySelector(".activity-toggle") as Element);
    expect(rawOnly?.textContent).toContain("No reasoning text or provider display summary was supplied");
  });

  it("renders emitted non-redacted thinking text separately from a provider summary", () => {
    const items: ActivityItem[] = [
      {
        seq: 0,
        kind: "reasoning",
        data: {
          status: "completed",
          text: "SENTINEL-THINKING-BODY",
          displaySummary: "Synthetic provider summary",
        },
      },
      {
        seq: 1,
        kind: "reasoning",
        data: { status: "completed", text: "TEXT-ONLY-SENTINEL" },
      },
    ];
    const task = makeTaskRecord("task-reasoning-text", {
      status: "running",
      activityCount: 2,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );

    // Nonempty reasoning is never collapsed: both blocks render as their own rows.
    expect(container.querySelector(".activity-reasoning-group")).toBeNull();
    const withBoth = container.querySelector<HTMLElement>('li[data-seq="0"]');
    expect(withBoth?.textContent).toContain("Synthetic provider summary");
    fireEvent.click(withBoth?.querySelector(".activity-toggle") as Element);
    expect(withBoth?.textContent).toContain("Provider display summary");
    expect(withBoth?.textContent).toContain("Emitted thinking");
    expect(withBoth?.querySelector(".activity-reasoning-summary")?.textContent).toBe("Synthetic provider summary");
    expect(withBoth?.querySelector(".activity-reasoning-text")?.textContent).toBe("SENTINEL-THINKING-BODY");

    const textOnly = container.querySelector<HTMLElement>('li[data-seq="1"]');
    expect(textOnly?.textContent).toContain("TEXT-ONLY-SENTINEL");
    fireEvent.click(textOnly?.querySelector(".activity-toggle") as Element);
    expect(textOnly?.querySelector(".activity-reasoning-summary")).toBeNull();
    expect(textOnly?.querySelector(".activity-reasoning-text")?.textContent).toBe("TEXT-ONLY-SENTINEL");
  });

  it("treats a blank reasoning summary as absent and never invents reasoning content", () => {
    const items: ActivityItem[] = [
      {
        seq: 0,
        kind: "reasoning",
        data: { status: "completed", text: "   ", displaySummary: "   " },
      },
      { seq: 1, kind: "toolCall", data: { status: "completed", name: "Bash", input: { command: "ls" } } },
    ];
    const task = makeTaskRecord("task-reasoning-blank", {
      status: "finished",
      activityCount: 2,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );
    const row = container.querySelector<HTMLElement>('li[data-seq="0"]');
    expect(row?.textContent).toContain("No summary supplied");
    fireEvent.click(row?.querySelector(".activity-toggle") as Element);
    expect(row?.querySelector(".activity-reasoning-summary")).toBeNull();
    expect(row?.textContent).toContain("No reasoning text or provider display summary was supplied");
  });

  it("renders no reasoning row when the Harness reported no reasoning block", () => {
    const items: ActivityItem[] = [
      { seq: 0, kind: "message", data: { role: "assistant", status: "completed", text: "Done" } },
      { seq: 1, kind: "toolCall", data: { status: "completed", name: "Bash", input: { command: "ls" } } },
    ];
    const task = makeTaskRecord("task-no-reasoning", {
      status: "finished",
      activityCount: 2,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );
    expect(container.querySelector('[data-kind="reasoning"]')).toBeNull();
    expect(container.textContent).not.toContain("No summary supplied");
  });

  it("downloads archives from the task menu and reports unavailability", async () => {
    const getTaskArchive = vi.fn().mockRejectedValue(new HubApiError(404, "NotFound", "Missing"));
    const client = { getTaskArchive } as unknown as HubClient;
    const actions = (revision: number) => (
      <TaskActions task={makeTaskRecord("task-archive")} archiveRevision={revision} clientRef={{ current: client }} onCopyText={vi.fn()} />
    );
    const view = render(actions(0));
    fireEvent.click(screen.getByRole("button", { name: "Task actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Download archive" }));
    expect(getTaskArchive).toHaveBeenCalledWith("task-archive", expect.any(AbortSignal));
    expect((await screen.findByRole("alert")).textContent).toContain("not available yet");
    view.rerender(actions(1));
    expect(screen.getByRole("status").textContent).toContain("archive changed");
    expect(getTaskArchive).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Retry download" }));
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(getTaskArchive).toHaveBeenCalledTimes(2);
  });

  it("formats raw archive filename with myrlet, workerId, taskId, harnessKind, and timestamp", () => {
    const task = makeTaskRecord("task_01abc", {
      claimedWorkerId: "ZRS7E5TQ09WRHEXD",
      executorKind: "codex",
    });
    const fixedMs = Date.UTC(2026, 11, 5, 4, 22, 30);
    expect(archiveDownloadFilename(task, fixedMs)).toBe(
      "myrlet-ZRS7E5TQ09WRHEXD-task_01abc-codex-20261205T042230Z.jsonl",
    );
  });
});

describe("ActivityTabView focus idempotency", () => {
  const items: readonly ActivityItem[] = [
    {
      seq: 0,
      kind: "message",
      data: { role: "assistant", status: "completed", text: "start" },
    },
    {
      seq: 1,
      kind: "toolCall",
      data: {
        name: "Bash",
        input: { command: "cargo test" },
        output: "ok",
        isError: false,
        status: "completed",
      },
    },
  ];

  function expandState(container: HTMLElement): string | null {
    return container.querySelector('[data-seq="1"] button[aria-expanded]')?.getAttribute("aria-expanded") ?? null;
  }

  it("keeps a focused row open and does not re-scroll when the timeline is re-read", async () => {
    Element.prototype.scrollIntoView = vi.fn();
    const scroll = Element.prototype.scrollIntoView as unknown as ReturnType<typeof vi.fn>;
    const task = makeTaskRecord("task-focus", { activityCount: 2 });

    const view = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} focusSeq={1} />,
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
      <ActivityTabView task={task} activity={makeActivityState([...items])} onCopyText={vi.fn()} focusSeq={1} />,
    );
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 60));
    });

    expect(expandState(view.container)).toBe("true");
    expect(scroll.mock.calls.length).toBe(scrollsAfterFocus);
  });
});

it("keeps the reading anchor across incremental batches and counts only subsequent rows", async () => {
  const task = makeTaskRecord("paged-reader", { status: "running", activityCount: 6 });
  const pane = (count: number) => (
    <div className="detail-body">
      <ActivityTabView
        task={task}
        onCopyText={vi.fn()}
        activity={{ ...makeActivityState(allKinds.slice(0, count)), hasMore: count < 6 }}
      />
    </div>
  );
  const view = render(pane(2));
  const body = view.container.firstElementChild as HTMLElement;
  Object.defineProperties(body, { scrollHeight: { value: 1200 }, clientHeight: { value: 300 } });
  body.scrollTo = vi.fn();
  body.scrollTop = 120;
  fireEvent.scroll(body);
  view.rerender(pane(4));
  view.rerender(pane(6));
  await act(async () => {
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
  expect(body.scrollTo).not.toHaveBeenCalled();
  expect(body.scrollTop).toBe(120);
  fireEvent.click(screen.getByText(/Jump to live · 4/));
  expect(body.scrollTo).toHaveBeenCalledWith({ top: 1200, behavior: "auto" });
});

it("renders Assistant Markdown, copy icon and a stable event clock on expansion", async () => {
  const item: ActivityItem = {
    seq: 1,
    timestampMs: 1234,
    kind: "message",
    data: {
      role: "assistant",
      status: "completed",
      text: "## Delivered\n\n**Done** https://example.com",
    },
  };
  const { container } = render(
    <ActivityTabView
      task={makeTaskRecord("timestamp")}
      activity={makeActivityState([item])}
      onCopyText={vi.fn()}
    />,
  );
  const clock = container.querySelector("time");
  expect(clock?.dateTime).toBe(new Date(1234).toISOString());
  expect(clock?.textContent).toMatch(/^\d{2}:\d{2}:\d{2}$/);
  expect(container.querySelector(".activity-controls .activity-spark")).toBeNull();
  fireEvent.click(container.querySelector(".activity-toggle")!);
  expect(await screen.findByRole("heading", { name: "Delivered" })).toBeTruthy();
  expect(screen.getByRole("link").getAttribute("href")).toContain("example.com");
  expect(screen.getByTitle("Copy message").querySelector("svg")).toBeTruthy();
  expect(container.querySelector("time")).toBe(clock);
});

it("uses source time before Hub receipt time, identifies the source, and keeps seq order", () => {
  const items: ActivityItem[] = [
    {
      seq: 0,
      timestampMs: 9000,
      receivedAtMs: 5000,
      kind: "error",
      data: { text: "native clock skew" },
    },
    {
      seq: 1,
      receivedAtMs: 6000,
      kind: "error",
      data: { text: "receipt only" },
    },
    {
      seq: 2,
      kind: "error",
      data: { text: "neither time" },
    },
    {
      seq: 3,
      timestampMs: -5,
      receivedAtMs: 7000,
      kind: "error",
      data: { text: "invalid source fallback" },
    },
    {
      seq: 4,
      timestampMs: 1000,
      receivedAtMs: 8000,
      kind: "error",
      data: { text: "later seq earlier source" },
    },
  ];
  const view = render(
    <ActivityTabView
      task={makeTaskRecord("time-source", { activityCount: items.length })}
      activity={makeActivityState(items)}
      onCopyText={vi.fn()}
    />,
  );
  const rows = [...view.container.querySelectorAll<HTMLElement>(".activity-row")];
  expect(rows.map((row) => row.dataset.seq)).toEqual(["0", "1", "2", "3", "4"]);

  const sourceClock = rows[0].querySelector("time")!;
  expect(sourceClock.dateTime).toBe(new Date(9000).toISOString());
  expect(sourceClock.dataset.timeSource).toBe("source");
  expect(sourceClock.getAttribute("title")).toContain("Source time");

  const receiptClock = rows[1].querySelector("time")!;
  expect(receiptClock.dateTime).toBe(new Date(6000).toISOString());
  expect(receiptClock.dataset.timeSource).toBe("receipt");
  expect(receiptClock.getAttribute("title")).toContain("Hub receipt time");

  expect(rows[2].querySelector("time")).toBeNull();
  const fallback = rows[2].querySelector<HTMLElement>(".log-time")!;
  expect(fallback.dataset.timeSource).toBe("sequence");
  expect(fallback.textContent).toBe("#002");

  const invalidSourceClock = rows[3].querySelector("time")!;
  expect(invalidSourceClock.dateTime).toBe(new Date(7000).toISOString());
  expect(invalidSourceClock.dataset.timeSource).toBe("receipt");

  const outOfOrderClock = rows[4].querySelector("time")!;
  expect(outOfOrderClock.dateTime).toBe(new Date(1000).toISOString());
  expect(outOfOrderClock.dataset.timeSource).toBe("source");
  // Non-monotonic displayed times never reorder the list or change the sequence scrubber.
  expect(screen.getByRole("slider", { name: "Activity by sequence" })).toBeTruthy();
});

it("keeps activity search available during loading and after filtering to zero events", () => {
  const task = makeTaskRecord("busy", {
    activityCount: 493,
    status: "finished",
    run: { executorKind: "codex", sessionId: null, model: null, startedAtMs: 1, endedAtMs: 2 },
  });
  const view = render(
    <ActivityTabView task={task} activity={{ ...makeActivityState([]), loading: true }} onCopyText={vi.fn()} />,
  );
  const trigger = screen.getByRole("button", { name: "Search Activity" });
  view.rerender(<ActivityTabView task={task} activity={makeActivityState([allKinds[0]])} onCopyText={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /^Errors/ }));
  expect(screen.getByRole("button", { name: "Search Activity" })).toBe(trigger);
  fireEvent.click(trigger);
  expect(screen.getByRole("searchbox", { name: "Search Activity" })).toBeTruthy();
});

it("lets keyboard users scrub in event order without inventing missing timestamps", () => {
  const view = render(
    <ActivityTabView task={makeTaskRecord("scrub")} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />,
  );
  const slider = screen.getByRole("slider", { name: "Activity by sequence" });
  const target = view.container.querySelector<HTMLElement>('[data-seq="1"]')!;
  target.scrollIntoView = vi.fn();
  fireEvent.keyDown(slider, { key: "ArrowRight" });
  expect(target.scrollIntoView).toHaveBeenCalledOnce();
  expect(target.getAttribute("aria-current")).toBe("true");
  expect(slider.querySelectorAll("[data-message]")).toHaveLength(1);
  expect(slider.querySelectorAll("[data-error]")).toHaveLength(2);
  expect(target.querySelector("time")).toBeNull();
  expect(target.querySelector(".log-time")?.textContent).toBe("#001");
});

it("shows optional Round provenance on each Activity item without reordering the timeline", () => {
  const items: ActivityItem[] = [
    {
      seq: 0,
      roundNumber: 1,
      kind: "message",
      data: { role: "assistant", status: "completed", text: "first round" },
    },
    {
      seq: 1,
      kind: "message",
      data: { role: "assistant", status: "completed", text: "unknown origin" },
    },
    {
      seq: 2,
      roundNumber: 2,
      kind: "message",
      data: { role: "assistant", status: "completed", text: "second round" },
    },
  ];
  render(
    <ActivityTabView
      task={makeTaskRecord("round-provenance")}
      activity={makeActivityState(items)}
      onCopyText={vi.fn()}
    />,
  );
  expect(screen.getByRole("button", { name: /Round 1.*first round/ })).toBeTruthy();
  expect(screen.getByRole("button", { name: /Round 2.*second round/ })).toBeTruthy();
  expect(document.querySelector(".log-round")).toBeNull();
  const rows = document.querySelectorAll<HTMLElement>(".activity-row");
  expect([...rows].map((row) => row.dataset.seq)).toEqual(["0", "1", "2"]);
  expect([...rows].map(row => row.dataset.sourceRound)).toEqual(["1", undefined, "2"]);
  expect(document.querySelectorAll(".activity-round")).toHaveLength(2);
  expect(rows[1].closest(".activity-round")).toBeNull();
});

it("folds history by time and reply, reveals search hits, and restores the original sections", async () => {
  const task = makeTaskRecord("long", { rounds: emptyRoundStats({ observed: 9, settled: 8, current: 9 }) });
  const items = [8, 8, 9, 9].map((roundNumber, seq): ActivityItem => ({
    seq, roundNumber, kind: "message", data: { role: "assistant", text: `message ${seq}`, status: "completed" },
  }));
  const rounds = [8, 9].map(number => ({ number, taskId: task.id, startedAtMs: number * 60_000,
    endedAtMs: number === 9 ? null : number * 60_000 + 30_000, reason: number === 9 ? null : "idle" as const,
    knownSteps: 0, completedSteps: 0, requestId: null, hasResult: false, usage: null }));
  const view = render(<div className="detail-body"><ActivityTabView task={task} rounds={rounds}
    activity={makeActivityState(items)} onCopyText={vi.fn()} /></div>);
  const slider = screen.getByRole("slider");
  Object.defineProperty(slider, "clientWidth", { value: 320 });
  const port = view.container.firstElementChild!;
  port.getBoundingClientRect = () => new DOMRect(0, 0, 320, 100);
  const rows = view.container.querySelectorAll<HTMLElement>(".activity-list > li");
  rows.forEach((row, i) => { row.getBoundingClientRect = () => new DOMRect(0, (i - 1) * 36, 320, 36); });
  fireEvent.scroll(port);
  await waitFor(() => expect(slider.getAttribute("aria-valuetext")).toContain("Round 9"));
  const groups = () => [...view.container.querySelectorAll<HTMLDetailsElement>("details.activity-round")];
  expect(groups().map(group => group.open)).toEqual([false, true]);
  const summary = groups()[0].querySelector("summary")!;
  expect(summary.textContent).toContain("message 1");
  expect(summary.textContent).toContain("30s");
  expect(summary.textContent).not.toContain("Round");
  expect(summary.getAttribute("aria-label")).toContain("Round 8");
  fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "message 0" } });
  expect(groups().map(group => group.open)).toEqual([true]);
  expect(screen.getByRole("button", { name: /message 0/ })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Close search" }));
  expect(groups().map(group => group.open)).toEqual([false, true]);
  fireEvent.click(groups()[0].querySelector("summary")!);
  expect(groups()[0].open).toBe(true);
});

it("keeps a live section open when a new Round starts and exposes nested jumps", () => {
  const items = [8, 8, 9, 10].map((roundNumber, seq): ActivityItem => ({
    seq, roundNumber, kind: "reasoning", data: { status: "completed" },
  }));
  const timeline = (observed: number) => <ActivityTabView task={makeTaskRecord("live", {
    rounds: emptyRoundStats({ observed, current: observed, settled: observed - 1 }),
  })} activity={makeActivityState(items.slice(0, observed - 6))} onCopyText={vi.fn()} />;
  const view = render(timeline(9));
  const groups = () => [...view.container.querySelectorAll<HTMLDetailsElement>("details.activity-round")];
  expect(groups().map(group => group.open)).toEqual([false, true]);
  view.rerender(timeline(10));
  expect(groups().map(group => group.open)).toEqual([false, true, true]);
  const row = view.container.querySelector<HTMLElement>('[data-seq="0"]')!;
  row.scrollIntoView = vi.fn();
  fireEvent.keyDown(screen.getByRole("slider"), { key: "Home" });
  expect(groups()[0].open).toBe(true);
  expect(row.closest("details")?.open).toBe(true);
  expect(row.scrollIntoView).toHaveBeenCalledOnce();
});

it("keeps bulk changes through a refresh and reopens the tail on Bottom", async () => {
  const items = [1, 2, 3].map((roundNumber, seq): ActivityItem => ({
    seq, roundNumber, kind: "message", data: { role: "assistant", text: `entry ${seq}`, status: "completed" },
  }));
  const task = makeTaskRecord("bulk-rounds", { rounds: emptyRoundStats({ observed: 3 }) });
  const timeline = () => <ActivityTabView task={task} activity={makeActivityState([...items])} onCopyText={vi.fn()} />;
  const view = render(timeline());
  const states = () => [...view.container.querySelectorAll<HTMLDetailsElement>(".activity-round")].map(group => group.open);
  expect(states()).toEqual([false, false, true]);
  fireEvent.click(screen.getByRole("button", { name: "Expand all" }));
  expect(states()).toEqual([true, true, true]);
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  fireEvent.click(screen.getByRole("button", { name: "Collapse all" }));
  view.rerender(timeline());
  expect(states()).toEqual([false, false, false]);
  fireEvent.click(screen.getByRole("button", { name: "Bottom" }));
  expect(states()).toEqual([false, false, true]);
});

it("folds only consecutive plain turn boundaries in one known Round and preserves search and jumps", () => {
  const turn = (seq: number, roundNumber: number | null, phase: "start" | "end", stopReason?: string): ActivityItem => ({
    seq, roundNumber, kind: "lifecycle", data: { scope: "turn", phase, stopReason },
  });
  const items = [turn(1, 8, "end"), turn(2, 9, "start"), turn(3, 9, "end"), turn(4, 9, "start"),
    turn(5, 9, "end", "interrupted"), turn(6, 9, "start"), turn(7, null, "end"), turn(8, null, "start"),
    turn(9, 9, "end"), turn(11, 9, "start")];
  const task = makeTaskRecord("turns", { activityCount: items.length });
  const timeline = (loaded: ActivityItem[]) => <ActivityTabView task={task} activity={makeActivityState(loaded)} onCopyText={vi.fn()} />;
  const view = render(timeline(items.slice(0, 3)));
  expect(view.container.querySelector(".turn-boundary")).toBeNull();
  view.rerender(timeline(items));
  const groups = view.container.querySelectorAll<HTMLDetailsElement>(".activity-turn-group details");
  expect(groups).toHaveLength(1);
  expect(groups[0].open).toBe(false);
  expect([...groups[0].querySelectorAll<HTMLElement>("li")].map(row => row.dataset.seq)).toEqual(["3", "4"]);
  expect(view.container.querySelectorAll(".activity-list [data-seq]")).toHaveLength(items.length);
  expect(view.container.querySelector('[data-seq="7"]')?.closest(".activity-unattributed")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Expand all" }));
  expect(groups[0].open).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Collapse all" }));
  expect(groups[0].open).toBe(false);
  const slider = screen.getByRole("slider");
  for (const seq of [2, 3]) {
    view.container.querySelector<HTMLElement>(`[data-seq="${seq}"]`)!.scrollIntoView = vi.fn();
    fireEvent.keyDown(slider, { key: "ArrowRight" });
  }
  expect(groups[0].open).toBe(true);
  expect(slider.getAttribute("aria-valuetext")).toContain("Round 9 · #3");
  fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "turn" } });
  expect(view.container.querySelector(".turn-boundary")).toBeNull();
  expect(view.container.querySelectorAll(".activity-round-events > li")).toHaveLength(items.length);
});

it("makes a reported source keyboard-readable on non-expandable events", () => {
  const lifecycle = { kind: "lifecycle", data: { scope: "session", phase: "start" } } as const;
  const items: ActivityItem[] = [{ ...lifecycle, seq: 1, roundNumber: 23 }, { ...lifecycle, seq: 2 }];
  render(<ActivityTabView task={makeTaskRecord("lifecycle")} activity={makeActivityState(items)} onCopyText={vi.fn()} />);
  const [known, unknown] = document.querySelectorAll<HTMLElement>(".activity-row .log-line");
  expect(known.tabIndex).toBe(0);
  expect(known.querySelector(".visually-hidden")?.textContent).toBe("Round 23");
  expect(unknown.tabIndex).toBe(-1);
  expect(unknown.querySelector(".log-time .visually-hidden")).toBeNull();
});

it("shows a concise command while keeping its native name and full input accessible", () => {
  const item: ActivityItem = { seq: 9, kind: "toolCall", data: {
    name: "commandExecution", input: { command: "/bin/zsh -c 'cargo check'", cwd: "/repo" },
    status: "completed", output: "ok",
  } };
  const view = render(<ActivityTabView task={makeTaskRecord("command")}
    activity={makeActivityState([item])} onCopyText={vi.fn()} />);
  const toggle = screen.getByRole("button", { name: /commandExecution.*cargo check/ });
  expect(toggle.querySelector(".log-summary")?.textContent).toBe("cargo check");
  expect(toggle.querySelector(".log-tool")).toBeNull();
  expect(toggle.querySelector(".log-command-name")?.textContent).toBe("commandExecution");
  fireEvent.click(toggle);
  expect(view.container.querySelector(".activity-full-input")?.textContent).toContain("/repo");
  expect(view.container.querySelector(".activity-meta-line")?.textContent).toContain("commandExecution");
});

it("lets the Activity toolbar scroll away when it would cover a centered event", () => {
  const resizes = new Set<() => void>();
  vi.stubGlobal("ResizeObserver", class {
    readonly resize: () => void;
    constructor(resize: () => void) { this.resize = resize; }
    observe(element: Element) {
      if (element.matches(".activity-controls")) resizes.add(this.resize);
    }
    disconnect() { resizes.delete(this.resize); }
  });
  try {
    const view = render(<div className="detail-body">
      <ActivityTabView task={makeTaskRecord("short", { activityCount: allKinds.length })}
        activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />
    </div>);
    const controls = view.container.querySelector<HTMLElement>(".activity-controls")!;
    let height = 640;
    Object.defineProperty(view.container.firstElementChild!, "clientHeight", { get: () => height });
    Object.defineProperty(controls, "offsetHeight", { value: 229 });
    const resize = () => act(() => { for (const notify of resizes) notify(); });
    resize();
    expect(controls.hasAttribute("data-flow")).toBe(false);
    height = 244;
    resize();
    expect(controls.hasAttribute("data-flow")).toBe(true);
    height = 640;
    resize();
    expect(controls.hasAttribute("data-flow")).toBe(false);
    view.unmount();
    expect(resizes.size).toBe(0);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("restores the unfiltered position after looking at errors or clearing a search", () => {
  const view = render(<div className="detail-body">
    <ActivityTabView task={makeTaskRecord("reading", { activityCount: allKinds.length })}
      activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />
  </div>);
  const port = view.container.firstElementChild as HTMLElement;
  port.scrollTop = 813;
  const errors = screen.getByRole("button", { name: /^Errors/ });
  fireEvent.click(errors);
  expect(port.scrollTop).toBe(0);
  port.scrollTop = 64;
  fireEvent.click(screen.getByRole("button", { name: /^All\b/ }));
  expect(port.scrollTop).toBe(813);
  fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
  const search = screen.getByRole("searchbox");
  fireEvent.change(search, { target: { value: "cargo" } });
  expect(port.scrollTop).toBe(0);
  fireEvent.change(search, { target: { value: "no such event" } });
  fireEvent.keyDown(search, { key: "Escape", isComposing: true });
  expect((search as HTMLInputElement).value).toBe("no such event");
  fireEvent.keyDown(search, { key: "Escape" });
  expect(port.scrollTop).toBe(813);
  fireEvent.click(errors);
  expect(port.scrollTop).toBe(64);
});

it("keeps empty reasoning groups within one reported source", () => {
  const items = [1, 1, 2, 2, null, 2].map((roundNumber, seq): ActivityItem => ({
    seq, roundNumber, kind: "reasoning", data: { status: "completed" },
  }));
  const view = render(<ActivityTabView task={makeTaskRecord("sources")}
    activity={makeActivityState(items)} onCopyText={vi.fn()} />);
  const entries = [...view.container.querySelectorAll<HTMLElement>(".activity-round-events > li")];
  expect(entries.map(row => row.dataset.sourceRound)).toEqual(["1", "2", undefined, "2"]);
  expect(entries.map(row => row.querySelectorAll("li").length)).toEqual([2, 2, 0, 0]);
});

it("keeps a terminal empty timeline quiet and reveals controls on the first late event", () => {
  const task = makeTaskRecord("ended", { status: "finished", activityCount: 0 });
  const timeline = (items: ActivityItem[]) => (
    <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />
  );
  const view = render(timeline([]));
  expect(screen.getByRole("status").textContent).toBe("No Activity captured.");
  expect(screen.queryByRole("group", { name: "Filter Activity" })).toBeNull();
  view.rerender(timeline([allKinds[0]]));
  expect(screen.getByRole("group", { name: "Filter Activity" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Search Activity" })).toBeTruthy();
});

describe("ActivityTabView issue 355 presentation", () => {
  it("filters explicitly failed background jobs into Errors while keeping terminal success and unknown endings distinct", () => {
    const items: ActivityItem[] = [
      {
        seq: 1,
        kind: "backgroundTask",
        data: {
          taskId: "bg-fail",
          status: "completed",
          reportedStatus: "failed",
          description: "Nightly job",
          durationMs: 2500,
        },
      },
      {
        seq: 2,
        kind: "backgroundTask",
        data: { taskId: "bg-ok", status: "completed", reportedStatus: "completed", description: "Good job" },
      },
      {
        seq: 3,
        kind: "backgroundTask",
        data: { taskId: "bg-unknown", status: "incomplete", description: "Unknown job" },
      },
      {
        seq: 4,
        kind: "backgroundTask",
        data: { taskId: "bg-bare", status: "completed", reportedStatus: "timed_out" },
      },
    ];
    const task = makeTaskRecord("failed-background", { status: "finished", activityCount: items.length });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );
    const row = (seq: number) => container.querySelector<HTMLElement>(`li[data-seq="${seq}"]`);
    const shownSeqs = (): string[] =>
      Array.from(container.querySelectorAll("li.activity-row"), (element) => element.getAttribute("data-seq") ?? "");

    expect(row(1)?.dataset.error).toBe("true");
    expect(row(1)?.textContent).toContain("Background task reported failure");
    expect(row(1)?.textContent).toContain("Nightly job · failed");
    expect(row(4)?.dataset.error).toBe("true");
    expect(row(4)?.textContent).toContain("Reported timed_out");
    expect(row(2)?.dataset.error).toBeUndefined();
    expect(row(2)?.textContent).not.toContain("Background task reported failure");
    expect(row(3)?.dataset.error).toBeUndefined();
    expect(row(3)?.textContent).toContain("Incomplete");

    fireEvent.click(row(1)?.querySelector(".activity-toggle") as Element);
    expect(row(1)?.textContent).toContain("task bg-fail");
    expect(row(1)?.textContent).toContain("failed");
    expect(row(1)?.textContent).toContain("2.5s");

    const filters = within(screen.getByRole("group", { name: "Filter Activity" }));
    expect(filters.getByRole("button", { name: /^Errors/ }).textContent).toContain("2");
    expect(screen.getByRole("slider").querySelectorAll("[data-error]")).toHaveLength(2);
    fireEvent.click(filters.getByRole("button", { name: /^Errors/ }));
    expect(shownSeqs()).toEqual(["1", "4"]);
    expect(container.querySelector(".activity-count")?.textContent).toBe("2/4");
    expect(screen.getAllByRole("button", { name: "View surrounding records" })).toHaveLength(1);
    fireEvent.click(row(4)?.querySelector(".activity-toggle") as Element);
    expect(screen.getAllByRole("button", { name: "View surrounding records" })).toHaveLength(2);

    fireEvent.click(filters.getByRole("button", { name: /^All\b/ }));
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    fireEvent.change(search, { target: { value: "timed_out" } });
    expect(shownSeqs()).toEqual(["4"]);
    fireEvent.change(search, { target: { value: "Nightly" } });
    expect(shownSeqs()).toEqual(["1"]);
    fireEvent.change(search, { target: { value: "good job" } });
    expect(shownSeqs()).toEqual(["2"]);
  });

  it("presents unfamiliar system subtypes honestly for search, expansion and keyboard navigation", () => {
    const compaction = {
      seq: 1,
      kind: "unknown",
      sourceType: "system",
      sourceSubtype: "compaction_start",
      data: { count: 2, rawPayload: "SECRET_RAW", signature: "SECRET_SIG" },
    } as unknown as ActivityItem;
    const progress: ActivityItem = {
      seq: 2,
      kind: "unknown",
      sourceType: "system",
      sourceSubtype: "task_progress",
      data: { count: 1 },
    };
    const generic: ActivityItem = {
      seq: 3,
      kind: "unknown",
      sourceType: "new_event",
      data: { count: 1 },
    };
    const task = makeTaskRecord("system-subtypes", { status: "finished", activityCount: 3 });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState([compaction, progress, generic])} onCopyText={vi.fn()} />,
    );
    const row = (seq: number) => container.querySelector<HTMLElement>(`li[data-seq="${seq}"]`);
    expect(row(1)?.textContent).toContain("Unknown system event");
    expect(row(1)?.textContent).toContain("system · compaction_start");
    expect(row(1)?.textContent).not.toContain("SECRET_");
    expect(row(3)?.textContent).toContain("Unknown event");
    expect(row(3)?.textContent).toContain("new_event");

    const toggle = screen.getByRole("button", { name: /Unknown system event.*compaction_start.*expand/ });
    fireEvent.click(toggle);
    expect(row(1)?.textContent).toContain("type: system");
    expect(row(1)?.textContent).toContain("subtype: compaction_start");
    expect(row(1)?.textContent).toContain("count: 2");
    expect(row(1)?.textContent).toContain("does not recognize this native event");

    const filters = within(screen.getByRole("group", { name: "Filter Activity" }));
    expect(filters.getByRole("button", { name: /^Errors/ }).textContent).toContain("0");
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    const shownSeqs = (): string[] =>
      Array.from(container.querySelectorAll("li.activity-row"), (element) => element.getAttribute("data-seq") ?? "");
    fireEvent.change(search, { target: { value: "compaction_start" } });
    expect(shownSeqs()).toEqual(["1"]);
    fireEvent.change(search, { target: { value: "task_progress" } });
    expect(shownSeqs()).toEqual(["2"]);
    fireEvent.change(search, { target: { value: "system" } });
    expect(shownSeqs()).toEqual(["1", "2"]);
    fireEvent.change(search, { target: { value: "" } });

    const slider = screen.getByRole("slider", { name: "Activity by sequence" });
    fireEvent.keyDown(slider, { key: "ArrowRight" });
    expect(slider.getAttribute("aria-valuetext")).toContain("Unknown system event · system · task_progress");
    expect(row(2)?.getAttribute("aria-current")).toBe("true");
  });

  it("compacts metadata-only reasoning without inventing summaries or exposing hidden fields", () => {
    const hidden = {
      seq: 1,
      kind: "reasoning",
      data: {
        status: "completed",
        durationMs: 1200,
        estimatedTokens: 40,
        rawThinking: "SECRET_THINKING",
        encrypted: "SECRET_ENCRYPTED",
      },
    } as unknown as ActivityItem;
    const second: ActivityItem = {
      seq: 2,
      kind: "reasoning",
      data: { status: "completed", durationMs: 800, estimatedTokens: 10 },
    };
    const summary: ActivityItem = {
      seq: 3,
      kind: "reasoning",
      data: { status: "completed", displaySummary: "Provider summary" },
    };
    const tool: ActivityItem = {
      seq: 4,
      kind: "toolCall",
      data: { status: "completed", name: "Bash", input: { command: "ls" } },
    };
    const items = [hidden, second, summary, tool];
    const task = makeTaskRecord("compact-reasoning", { status: "finished", activityCount: 4 });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );
    expect(container.textContent).not.toContain("SECRET_");

    const group = container.querySelector(".activity-reasoning-group");
    const groupSummary = group?.querySelector(":scope > details > summary");
    expect(groupSummary?.querySelector(".log-summary")?.textContent).toBe(
      "2 reasoning steps · no summary supplied · ~50 tokens",
    );
    expect(groupSummary?.querySelector(".activity-duration-badge")?.textContent).toBe("2.0s");
    const firstMetadataRow = container.querySelector<HTMLElement>('li[data-seq="1"]');
    expect(firstMetadataRow?.textContent).toContain("No summary supplied · ~40 tokens");
    expect(firstMetadataRow?.textContent?.match(/1\.2s/g)).toHaveLength(1);
    expect(firstMetadataRow?.querySelector(".activity-duration-badge")?.textContent).toBe("1.2s");
    expect(firstMetadataRow?.querySelector(".activity-toggle")?.getAttribute("aria-label")?.match(/1\.2s/g)).toHaveLength(1);
    const secondMetadataRow = container.querySelector<HTMLElement>('li[data-seq="2"]');
    expect(secondMetadataRow?.textContent).toContain("No summary supplied · ~10 tokens");
    expect(secondMetadataRow?.textContent?.match(/800ms/g)).toHaveLength(1);
    expect(secondMetadataRow?.querySelector(".activity-duration-badge")?.textContent).toBe("800ms");
    expect(secondMetadataRow?.querySelector(".activity-toggle")?.getAttribute("aria-label")?.match(/800ms/g)).toHaveLength(1);
    const summaryRow = container.querySelector<HTMLElement>('li[data-seq="3"]');
    expect(summaryRow?.closest(".activity-reasoning-group")).toBeNull();
    expect(summaryRow?.textContent).toContain("Provider summary");
    expect(container.querySelector(".activity-count")?.textContent).toBe("4 events");

    const filters = within(screen.getByRole("group", { name: "Filter Activity" }));
    expect(filters.getByRole("button", { name: /^Errors/ }).textContent).toContain("0");
    expect(filters.getByRole("button", { name: /^Edits/ }).textContent).toContain("0");

    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    const shownSeqs = (): string[] =>
      Array.from(container.querySelectorAll("li.activity-row"), (element) => element.getAttribute("data-seq") ?? "");
    fireEvent.change(search, { target: { value: "1.2s" } });
    expect(shownSeqs()).toEqual(["1"]);
    expect(container.querySelector(".activity-count")?.textContent).toBe("1/4");
    fireEvent.change(search, { target: { value: "SECRET_THINKING" } });
    expect(shownSeqs()).toEqual([]);
    fireEvent.change(search, { target: { value: "" } });

    const slider = screen.getByRole("slider", { name: "Activity by sequence" });
    fireEvent.keyDown(slider, { key: "ArrowRight" });
    expect(slider.getAttribute("aria-valuetext")).toContain(
      "#2 Reasoning · No summary supplied · 800ms · ~10 tokens",
    );
  });

  it("updates Errors, counts, search and sequence navigation across late arrivals and partial pages", () => {
    const message: ActivityItem = {
      seq: 1,
      kind: "message",
      data: { role: "assistant", status: "completed", text: "start" },
    };
    const unknown: ActivityItem = {
      seq: 2,
      kind: "unknown",
      sourceType: "system",
      sourceSubtype: "task_progress",
      data: { count: 1 },
    };
    const failed: ActivityItem = {
      seq: 4,
      kind: "backgroundTask",
      data: { taskId: "bg-late", status: "completed", reportedStatus: "failed", description: "Late failure" },
    };
    const task = makeTaskRecord("late-paged", { status: "running", activityCount: 3 });
    const pane = (items: readonly ActivityItem[], hasMore: boolean) => (
      <ActivityTabView
        task={task}
        activity={{ ...makeActivityState(items), hasMore }}
        onCopyText={vi.fn()}
      />
    );
    const view = render(pane([message], true));
    const shownSeqs = (): string[] =>
      Array.from(view.container.querySelectorAll("li.activity-row"), (element) => element.getAttribute("data-seq") ?? "");
    const filters = within(screen.getByRole("group", { name: "Filter Activity" }));
    expect(filters.getByRole("button", { name: /^Errors/ }).textContent).toContain("0");

    // A late system event arrives while more pages remain, then a late failed job.
    view.rerender(pane([message, unknown], true));
    expect(shownSeqs()).toEqual(["1", "2"]);
    expect(view.container.querySelector<HTMLElement>('li[data-seq="2"]')?.textContent).toContain(
      "system · task_progress",
    );
    fireEvent.click(filters.getByRole("button", { name: /^Errors/ }));
    expect(screen.getByRole("status").textContent).toContain("No reported errors in loaded events.");
    expect(screen.getByRole("button", { name: "Load more records" })).toBeTruthy();

    view.rerender(pane([message, unknown, failed], false));
    expect(filters.getByRole("button", { name: /^Errors/ }).textContent).toContain("1");
    expect(shownSeqs()).toEqual(["4"]);
    expect(view.container.querySelector(".activity-count")?.textContent).toBe("1/3");
    expect(screen.queryByRole("button", { name: "Load more records" })).toBeNull();

    fireEvent.click(filters.getByRole("button", { name: /^All\b/ }));
    expect(shownSeqs()).toEqual(["1", "2", "4"]);
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    fireEvent.change(search, { target: { value: "task_progress" } });
    expect(shownSeqs()).toEqual(["2"]);
    expect(view.container.querySelector(".activity-count")?.textContent).toBe("1/3");
    fireEvent.change(search, { target: { value: "Late failure" } });
    expect(shownSeqs()).toEqual(["4"]);
    fireEvent.change(search, { target: { value: "" } });

    const slider = screen.getByRole("slider", { name: "Activity by sequence" });
    expect(slider.getAttribute("aria-valuemax")).toBe("3");
    fireEvent.keyDown(slider, { key: "ArrowRight" });
    expect(slider.getAttribute("aria-valuetext")).toContain("Unknown system event · system · task_progress");
  });
});

describe("ActivityTabView historical message placeholders", () => {
  const emptyMessage = (seq: number): ActivityItem => ({
    seq,
    kind: "message",
    data: { role: "assistant", status: "completed", text: "" },
  });
  const whitespaceMessage = (seq: number): ActivityItem => ({
    seq,
    kind: "message",
    data: { role: "assistant", status: "completed", text: " \n\t " },
  });
  const tool = (seq: number, command = "echo kept"): ActivityItem => ({
    seq,
    kind: "toolCall",
    data: {
      status: "completed",
      name: "Bash",
      input: { command },
      output: "kept",
      isError: false,
    },
  });

  it("hides legacy empty and whitespace-only messages without renumbering real events", () => {
    const items: ActivityItem[] = [
      emptyMessage(0),
      tool(1),
      whitespaceMessage(2),
      {
        seq: 3,
        kind: "message",
        data: { role: "assistant", status: "completed", text: "Real answer" },
      },
      {
        seq: 4,
        kind: "message",
        data: { role: "assistant", status: "running", text: "" },
      },
    ];
    const task = makeTaskRecord("legacy-placeholders", {
      status: "finished",
      activityCount: items.length,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );
    const shownSeqs = (): string[] =>
      Array.from(
        container.querySelectorAll("li.activity-row"),
        (element) => element.getAttribute("data-seq") ?? "",
      );

    expect(shownSeqs()).toEqual(["1", "3"]);
    expect(container.querySelector(".activity-count")?.textContent).toBe("2 events");
    const filters = within(screen.getByRole("group", { name: "Filter Activity" }));
    expect(filters.getByRole("button", { name: "Key Milestones" })).toBeTruthy();
    expect(filters.getByRole("button", { name: /^Errors/ }).textContent).toContain("0");

    fireEvent.click(filters.getByRole("button", { name: "Key Milestones" }));
    expect(shownSeqs()).toEqual(["1", "3"]);
    expect(container.querySelector(".activity-count")?.textContent).toContain("2/2");
    fireEvent.click(filters.getByRole("button", { name: /^All\b/ }));

    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    fireEvent.change(search, { target: { value: "kept" } });
    expect(shownSeqs()).toEqual(["1"]);
    fireEvent.change(search, { target: { value: "answer" } });
    expect(shownSeqs()).toEqual(["3"]);
    fireEvent.change(search, { target: { value: "" } });
    expect(shownSeqs()).toEqual(["1", "3"]);

    const slider = screen.getByRole("slider", { name: "Activity by sequence" });
    expect(slider.getAttribute("aria-valuemax")).toBe("2");
    fireEvent.keyDown(slider, { key: "ArrowRight" });
    expect(
      container.querySelector<HTMLElement>('li[data-seq="3"]')?.getAttribute("aria-current"),
    ).toBe("true");
    expect(container.querySelector<HTMLElement>('li[data-seq="1"]')?.dataset.seq).toBe("1");
  });

  it("keeps pagination and load-more working across pages containing legacy placeholders", () => {
    const task = makeTaskRecord("legacy-paged", { status: "running", activityCount: 4 });
    const loadMore = vi.fn(async () => undefined);
    const activity = (items: readonly ActivityItem[], hasMore: boolean) => ({
      ...makeActivityState(items),
      hasMore,
      loadMore,
    });
    const view = render(
      <ActivityTabView task={task} activity={activity([emptyMessage(0), tool(1)], true)} onCopyText={vi.fn()} />,
    );
    const shownSeqs = (): string[] =>
      Array.from(
        view.container.querySelectorAll("li.activity-row"),
        (element) => element.getAttribute("data-seq") ?? "",
      );

    expect(shownSeqs()).toEqual(["1"]);
    loadMore.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Load more records" }));
    expect(loadMore).toHaveBeenCalledOnce();

    view.rerender(
      <ActivityTabView
        task={task}
        activity={activity(
          [
            emptyMessage(0),
            tool(1),
            whitespaceMessage(2),
            {
              seq: 3,
              kind: "message",
              data: { role: "assistant", status: "completed", text: "Later answer" },
            },
          ],
          false,
        )}
        onCopyText={vi.fn()}
      />,
    );
    expect(shownSeqs()).toEqual(["1", "3"]);
    expect(screen.queryByRole("button", { name: "Load more records" })).toBeNull();
    expect(view.container.querySelector(".activity-count")?.textContent).toBe("2 events");
  });

  it("shows the quiet empty state when history contains only legacy message placeholders", () => {
    const items = [emptyMessage(0), whitespaceMessage(1)];
    const task = makeTaskRecord("only-placeholders", {
      status: "finished",
      activityCount: items.length,
    });
    const { container } = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
    );

    expect(container.querySelectorAll("li.activity-row")).toHaveLength(0);
    expect(screen.getByRole("status").textContent).toBe("No Activity captured.");
    expect(screen.queryByRole("group", { name: "Filter Activity" })).toBeNull();
  });

  it("selects and expands a real row after hidden legacy placeholders", async () => {
    Element.prototype.scrollIntoView = vi.fn();
    const items = [emptyMessage(0), tool(1)];
    const task = makeTaskRecord("legacy-focus", { activityCount: items.length });
    const view = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(items)}
        onCopyText={vi.fn()}
        focusSeq={1}
      />,
    );

    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 200));
    });
    expect(
      view.container
        .querySelector('[data-seq="1"] button[aria-expanded]')
        ?.getAttribute("aria-expanded"),
    ).toBe("true");
    expect(view.container.querySelector('li[data-seq="0"]')).toBeNull();
  });
});

it("defaults to milestones, jumps to errors and folds successful repeated tools in All", () => {
  const items: ActivityItem[] = [allKinds[0], allKinds[1], ...[2,3].map(seq => ({
    seq, kind: "toolCall" as const, data: { name: "Read", status: "completed" as const },
  })), { seq: 4, kind: "toolCall", data: { name: "Edit", status: "completed" } }];
  const view = render(<Timeline task={makeTaskRecord("story", { activityCount: 5 })} activity={makeActivityState(items)} onCopyText={vi.fn()} />);
  expect(view.getByText("Key Milestones").getAttribute("aria-pressed")).toBe("true");
  expect(view.getByText("Read 2 files").closest("details")?.open).toBe(false);
  expect(view.queryByLabelText("Jump to 1 error")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Errors 1" }));
  expect(document.activeElement?.closest("[data-seq]")?.getAttribute("data-seq")).toBe("1");
  expect(view.queryByRole("slider")).toBeNull();
  expect(view.container.querySelector('[data-seq="1"]')).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: /^All / }));
  fireEvent.click(view.getByText("Read 2 files"));
  expect(view.container.querySelector("details.activity-disclosure[open]")).toBeTruthy();
});

it("keeps a Round's embedded log independent of the live reader's filter and following position", () => {
  const task = makeTaskRecord("separate", { status: "running", activityCount: 2 });
  const activity = makeActivityState(allKinds.slice(0, 2).map(item => ({ ...item, roundNumber: 1 })));
  const show = (round?: number) => <ActivityUiCacheProvider>
    <Timeline task={task} activity={activity} onCopyText={vi.fn()} round={round} />
  </ActivityUiCacheProvider>;
  const view = render(show());
  fireEvent.click(view.getByRole("button", { name: "Errors 1" }));
  view.rerender(show(1));
  expect(view.getByRole("button", { name: "All 2" }).getAttribute("aria-pressed")).toBe("true");
  expect(view.getByLabelText("Bottom").getAttribute("data-following")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: "Key Milestones" }));
  view.rerender(show());
  expect(view.getByRole("button", { name: "Errors 1" }).getAttribute("aria-pressed")).toBe("true");
});

it("splits long exploration into bounded milestones while keeping every event expandable", () => {
  const items: ActivityItem[] = Array.from({ length: 43 }, (_, i) => ({ seq: i + 1, timestampMs: 1000 * i,
    kind: "toolCall", data: { name: "Bash", status: "completed" } }));
  const view = render(<Timeline task={makeTaskRecord("long", { activityCount: items.length })}
    activity={makeActivityState(items)} onCopyText={vi.fn()} />);
  expect(view.getAllByText("Ran 20 commands")).toHaveLength(2);
  expect(view.getByText("Ran 3 commands")).toBeTruthy();
  expect(view.container.querySelector(".tool-batch-end")).toBeNull();
  expect(view.container.querySelectorAll("li[data-seq]")).toHaveLength(43);
});

it("returns from surrounding records to the same filtered error and search", () => {
  const view = render(<Timeline task={makeTaskRecord("context", { activityCount: 3 })}
    activity={makeActivityState(allKinds.slice(0, 3))} initialFilter="errors" onCopyText={vi.fn()} />);
  fireEvent.click(view.getByRole("button", { name: "Search Activity" }));
  fireEvent.change(view.getByRole("searchbox"), { target: { value: "cargo" } });
  const row = () => view.container.querySelector('[data-seq="1"] > .log-line')!;
  fireEvent.click(row());
  fireEvent.click(view.getByRole("button", { name: "View surrounding records" }));
  expect(view.getByRole("button", { name: "All 3" }).getAttribute("aria-pressed")).toBe("true");
  expect(document.activeElement).toBe(row());
  fireEvent.click(view.getByRole("button", { name: "Back to errors" }));
  expect(view.getByRole("button", { name: "Errors 1" }).getAttribute("aria-pressed")).toBe("true");
  expect((view.getByRole("searchbox") as HTMLInputElement).value).toBe("cargo");
  expect(row().getAttribute("aria-expanded")).toBe("true");
  expect(document.activeElement).toBe(row());
  expect(view.queryByRole("button", { name: "Back to errors" })).toBeNull();
});

it("locates a timed tool inside a collapsed batch, even when a different filter is active", async () => {
  const items: ActivityItem[] = [1, 2, 3].map(seq => ({ seq, kind: "toolCall",
    data: { status: "completed", name: "Read", durationMs: 30 * seq, isError: seq === 3 } }));
  const view = render(<Timeline task={makeTaskRecord("calls", { activityCount: items.length })}
    activity={makeActivityState(items)} onCopyText={vi.fn()} />);
  const timing = view.getByRole("button", { name: /Timing.*3 timed calls/ });
  expect(timing.getAttribute("aria-expanded")).toBe("false");
  expect(view.queryByRole("group", { name: "Tool durations, longest first" })).toBeNull();
  fireEvent.click(timing);
  const ranked = view.container.querySelectorAll(".timing-calls button");
  expect(Array.from(ranked, row => row.getAttribute("data-tool"))).toEqual(["3", "2", "1"]);
  expect(ranked[0].hasAttribute("data-error")).toBe(true);
  fireEvent.click(view.container.querySelector('[data-filter="errors"]')!);
  fireEvent.click(ranked[1]);
  await waitFor(() => {
    const row = view.container.querySelector('.activity-row[data-seq="2"][aria-current="true"]');
    expect(row).toBeTruthy();
    expect(row?.closest("details")?.open).toBe(true);
    expect(row?.getAttribute("data-expanded")).toBe("true");
    expect(document.activeElement).toBe(row?.querySelector(".log-line"));
  });
});


it("keeps outputs, nonterminal calls and normalized edits visible without hiding their original tool names", () => {
  const items: ActivityItem[] = [
    { seq: 1, kind: "toolCall", data: { name: "NativePatch", category: "edit", status: "completed", input: { path: "main.ts" } } },
    { seq: 2, kind: "toolCall", data: { name: "Edit", category: "other", status: "completed" } },
    { seq: 3, kind: "toolCall", data: { name: "Invoke", category: "mcp", status: "running" } },
    { seq: 4, kind: "output", data: { text: "Published build" } },
  ];
  const view = render(<Timeline task={makeTaskRecord("report", { activityCount: items.length })}
    activity={makeActivityState(items)} onCopyText={vi.fn()} />);
  const rows = () => Array.from(view.container.querySelectorAll<HTMLElement>("li[data-seq]"), row => row.dataset.seq);
  expect(rows()).toEqual(["1", "3", "4"]);
  expect(view.getByText("Published build")).toBeTruthy();
  fireEvent.click(view.getByRole("button", { name: "Edits 1" }));
  expect(rows()).toEqual(["1"]);
  expect(view.container.querySelector(".log-tool")?.textContent).toBe("NativePatch");
  fireEvent.click(view.getByRole("button", { name: "All 4" }));
  expect(rows()).toEqual(["1", "2", "3", "4"]);
});

it("previews reported command names and leaves corrected errors out of the batch", () => {
  const items: ActivityItem[] = ["cd /work && git status", "git diff", "cd repo\ncargo check"].map((command, i) => ({
    seq: i + 1, kind: "toolCall", data: { name: "commandExecution", category: "shell", status: "completed", input: { command } },
  }));
  const show = (events: ActivityItem[]) => <Timeline task={makeTaskRecord("batch", { activityCount: 3 })}
    activity={makeActivityState(events)} onCopyText={vi.fn()} />;
  const view = render(show(items));
  expect(view.container.querySelector(".batch-preview")?.textContent).toBe("git · cargo");
  fireEvent.click(view.getByText("Ran 3 commands"));
  expect(view.container.querySelector(".activity-disclosure[open] .activity-children")?.textContent).toContain("cargo check");
  view.rerender(show([items[0], { seq: 2, kind: "toolCall", data: { name: "commandExecution", status: "completed", isError: true } }, items[2]]));
  expect(view.container.querySelector(".tool-batch")).toBeNull();
  expect(view.container.querySelector('[data-seq="2"][data-error]')).toBeTruthy();
});

it("previews eight shell lines, copies the original command and preserves literal escapes", () => {
  const command = ["cd /tmp", "printf '\\n'", ...Array.from({ length: 7 }, (_, i) => `  echo ${i}`)].join("\n");
  const copy = vi.fn();
  const item: ActivityItem = { seq: 5, kind: "toolCall", data: {
    name: "Bash", status: "completed", input: { command, cwd: "/repo" }, isError: true, output: "oops", truncated: true,
  } };
  const view = render(<ActivityTabView task={makeTaskRecord("script")} activity={makeActivityState([item])} onCopyText={copy} />);
  fireEvent.click(screen.getByRole("button", { name: /Bash.*expand/ }));
  expect(screen.getByText("Output · truncated")).toBeTruthy();
  const code = view.container.querySelector('[data-io="input"] pre')!;
  expect(code.textContent).toBe(command.split("\n").slice(0, 8).join("\n"));
  fireEvent.click(screen.getByRole("button", { name: "Copy command" }));
  expect(copy).toHaveBeenCalledWith("Command", command);
  fireEvent.click(screen.getByText("Show 1 more line"));
  expect(code.textContent).toBe(command);
  fireEvent.click(screen.getByText("Show less"));
  expect(code.textContent).not.toContain("echo 6");
});

it("shows five slowest measured calls first and can open every other timed call", () => {
  const items: ActivityItem[] = [0, 40, 60, 20, 40, 10, 30, null].map((durationMs, seq) => ({ seq, kind: "toolCall",
    data: { name: "Bash", durationMs, status: "completed" } }));
  const view = render(<Timeline task={makeTaskRecord("timing-range", { activityCount: items.length })}
    activity={makeActivityState(items)} onCopyText={vi.fn()} />);
  const toggle = view.getByRole("button", { name: /Timing.*7 timed calls/ });
  const tools = () => Array.from(view.container.querySelectorAll<HTMLElement>(".timing-calls button"), row => row.dataset.tool);
  fireEvent.click(toggle);
  expect(tools()).toEqual(["2", "1", "4", "6", "3"]);
  fireEvent.click(view.getByRole("button", { name: "Show all 7" }));
  expect(tools()).toEqual(["2", "1", "4", "6", "3", "5", "0"]);
  fireEvent.click(view.getByRole("button", { name: /Jump to Bash #0/ }));
  expect(view.container.querySelector('[data-seq="0"]')?.getAttribute("aria-current")).toBe("true");
  fireEvent.click(toggle);
  expect(tools()).toHaveLength(5);
  expect(view.container.querySelector('.timing-calls button[tabindex="0"]')?.getAttribute("data-tool")).toBe("2");
});

it("scopes rows, errors, search and parent indentation to explicit round provenance across pages", () => {
  const task = makeTaskRecord("rounds", { activityCount: 4 });
  const before = [{ ...allKinds[0], roundNumber: 1 }, { ...allKinds[1], roundNumber: null }];
  const partial = { ...makeActivityState(before), hasMore: true };
  const show = (activity: TaskActivityState, round?: number) =>
    <Timeline task={task} activity={activity} round={round} groupNative onCopyText={vi.fn()} />;
  const view = render(show(partial, 2));
  expect(screen.getByText(/No activity for Round 2 in loaded records/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Load more records" }));
  expect(partial.loadMore).toHaveBeenCalledOnce();
  const activity = makeActivityState([...before, { ...allKinds[2], roundNumber: 2, parentSeq: 0 },
    { ...allKinds[3], roundNumber: 2, parentSeq: 2 }]);
  view.rerender(show(activity, 2));
  expect(screen.getByRole("button", { name: "All 2" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Errors 1" })).toBeTruthy();
  expect(view.container.querySelector('[data-seq="2"][data-native-child]')).toBeNull();
  expect(view.container.querySelector('[data-seq="4"][data-native-child]')).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "cargo test" } });
  expect(screen.getByText("No match in 2 entries.")).toBeTruthy();
  view.rerender(show(activity, 3));
  expect(screen.getByText("No activity attributed to Round 3.")).toBeTruthy();
  view.rerender(show(activity));
  expect(screen.getByRole("button", { name: "All 4" })).toBeTruthy();
});
