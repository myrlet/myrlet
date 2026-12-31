import { ActivityWaterfall } from "./activity/ActivityWaterfall";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";

import type { ActivityItem, RoundSummary } from "../../api/types";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { ActivityUiCacheProvider } from "../../state/ActivityUiCacheContext";
import { emptyRoundStats, makeTaskRecord } from "../../test/fixtures";
import { archiveDownloadFilename } from "./activityFacts";
import { TaskActions } from "./TaskActions";
import { HubApiError } from "../../api/http";
import type { HubClient } from "../../api/client";
import { ActivityTabView as Timeline, type ActivityTabViewProps } from "./ActivityTabView";

// Existing native log, pagination and scroll tests exercise the full All view.
function ActivityTabView(props: ActivityTabViewProps) {
  return <Timeline initialFilter="all" {...props} />;
}

function filterSelect(root: HTMLElement = document.body): HTMLSelectElement {
  return within(root).getByRole("combobox", { name: "Filter Activity" }) as HTMLSelectElement;
}

function selectFilter(value: string, root: HTMLElement = document.body) {
  fireEvent.change(filterSelect(root), { target: { value } });
}

function optionText(value: string, root: HTMLElement = document.body): string {
  return filterSelect(root).querySelector<HTMLOptionElement>(`option[value="${value}"]`)?.textContent ?? "";
}

// jsdom omits scrollIntoView. Only the two focus tests need to supply it.
function mockScrollIntoView() {
  const scroll = vi.fn();
  const original = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
  Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: scroll });
  onTestFinished(() => {
    if (original) Object.defineProperty(Element.prototype, "scrollIntoView", original);
    else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  });
  return scroll;
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function mockFrames() {
  vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
  return () => act(() => { vi.advanceTimersToNextFrame(); });
}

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

function renderFinishedActivity(id: string, items: readonly ActivityItem[], activityCount: number) {
  const task = makeTaskRecord(id, { status: "finished", activityCount });
  return render(
    <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} />,
  );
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
    const { container } = renderFinishedActivity("task-kinds", allKinds, allKinds.length);

    expect(optionText("errors")).toContain("2");
    expect(screen.getByRole("button", { name: "2 errors" })).toBeTruthy();

    for (const item of allKinds) {
      const row = container.querySelector<HTMLElement>(`li[data-seq="${item.seq}"]`);
      expect(row, `row for seq ${item.seq}`).not.toBeNull();
      expect(row?.getAttribute("data-kind")).toBe(item.kind);
    }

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
    selectFilter("errors");
    expect(filterSelect().value).toBe("errors");
    expect(shownSeqs()).toEqual(["1", "2"]);

    // Keep notices and active background work alongside messages and errors.
    selectFilter("key");
    expect(shownSeqs()).toEqual(["0", "1", "2", "4", "6"]);

    // The compact toolbar always exposes the raw stream.
    const filterNames = Array.from(filterSelect().options, (opt) =>
      opt.textContent?.replace(/\s*\(\d+\)/g, "").trim(),
    );
    expect(filterNames).toEqual(["Key Milestones", "Tools", "Errors", "Edits", "All"]);
    expect(filterNames).not.toContain("Notifications");
  });

  it("renders a tool call generically from its native name, input, output and duration", () => {
    const { container } = renderFinishedActivity("task-tool", allKinds, allKinds.length);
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
    const { container } = renderFinishedActivity("task-omitted", allKinds, allKinds.length);
    const row = container.querySelector<HTMLElement>('li[data-seq="10"]') as HTMLElement;
    expect(row.getAttribute("data-kind")).toBe("omitted");
    expect(row.getAttribute("data-error")).toBeNull();
    expect(row.querySelector(".log-summary")?.textContent).toBe("Content omitted: 3000000 bytes");

    fireEvent.click(within(row).getByRole("button", { name: /expand/ }));
    expect(row.textContent).toContain("did not upload its content (3000000 bytes)");
    expect(row.textContent).toContain("archive");
  });

  it("opens the full-width search field from the compact search icon", () => {
    const { container } = renderFinishedActivity("task-search-open", allKinds, allKinds.length);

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

  it("keeps Escape inside search when tabbing through the reset and close buttons", () => {
    renderFinishedActivity("search-escape", allKinds, allKinds.length);
    selectFilter("tools");
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox");
    fireEvent.change(search, { target: { value: "cargo" } });
    const reset = screen.getByRole("button", { name: "Reset Activity search and filter" });
    reset.focus();
    fireEvent.keyDown(reset, { key: "Escape" });
    expect(document.activeElement).toBe(search);
    expect(filterSelect().value).toBe("tools");
    const close = screen.getByRole("button", { name: "Close search" });
    close.focus();
    fireEvent.keyDown(close, { key: "Escape" });
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Search Activity" }));
  });

  it("searches typed fields such as tool input, tool output, and background task descriptions", () => {
    const { container } = renderFinishedActivity("task-search", allKinds, allKinds.length);
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    const shownSeqs = (): string[] =>
      Array.from(
        container.querySelectorAll("li.activity-row"),
        (element) => element.getAttribute("data-seq") ?? "",
      );

    fireEvent.change(search, { target: { value: "cargo" } });
    expect(shownSeqs()).toEqual(["1"]);

    fireEvent.change(search, { target: { value: "exit 101" } });
    expect(shownSeqs()).toEqual(["1"]);

    fireEvent.change(search, { target: { value: "Building" } });
    expect(shownSeqs()).toEqual(["6"]);
  });

  it("reports matches across categories and restores search focus when showing them", () => {
    const task = makeTaskRecord("search-category", { activityCount: allKinds.length });
    render(<ActivityTabView task={task} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />);
    selectFilter("edits");
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const input = screen.getByRole("searchbox");
    fireEvent.change(input, { target: { value: "cargo" } });
    expect(filterSelect().value).toBe("edits");
    expect(optionText("errors")).toContain("1");
    expect(screen.queryByRole("button", { name: "Bottom" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show 1 match" }));
    expect(document.activeElement).toBe(input);
    fireEvent.click(screen.getByRole("button", { name: "Close search" }));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Search Activity" }));
  });

  it("groups consecutive reasoning events into a collapsible row while keeping individual items accessible", () => {
    const items: ActivityItem[] = [
      { seq: 0, kind: "reasoning", data: { status: "completed" } },
      { seq: 1, kind: "reasoning", data: { status: "completed" } },
      { seq: 2, kind: "toolCall", data: { status: "completed", name: "Bash", input: { command: "ls" } } },
    ];
    const { container } = renderFinishedActivity("task-reasoning", items, 3);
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
    const { container } = renderFinishedActivity("task-reasoning-empty-groups", items, items.length);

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
    const { container } = renderFinishedActivity("task-icon-actions", allKinds, allKinds.length);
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
    const { container } = renderFinishedActivity("task-reasoning-forms", items, 4);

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
    const { container } = renderFinishedActivity("task-reasoning-blank", items, 2);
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
    const { container } = renderFinishedActivity("task-no-reasoning", items, 2);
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

  it("keeps a focused row open and does not re-scroll when the timeline is re-read", () => {
    const frame = mockFrames();
    const scroll = mockScrollIntoView();
    const task = makeTaskRecord("task-focus", { activityCount: 2 });

    const view = render(
      <ActivityTabView task={task} activity={makeActivityState(items)} onCopyText={vi.fn()} focusSeq={1} />,
    );

    frame();
    expect(expandState(view.container)).toBe("true");
    const scrollsAfterFocus = scroll.mock.calls.length;
    expect(scrollsAfterFocus).toBe(1);

    // A hint-driven refresh replaces the items array; the same focus target
    // must stay open and must not scroll the reader again.
    view.rerender(
      <ActivityTabView task={task} activity={makeActivityState([...items])} onCopyText={vi.fn()} focusSeq={1} />,
    );
    frame();

    expect(expandState(view.container)).toBe("true");
    expect(scroll.mock.calls.length).toBe(scrollsAfterFocus);
  });
});

it.each([false, true])("reveals the selected round unless manually scrolled (manual=%s)", (manual) => {
  const task = makeTaskRecord("round-reader", { activityCount: 2 });
  const pane = (count: number, round?: number) => (
    <div className="bench-split">
      <div className="detail-body" style={{ overflowY: "visible" }}>
        <ActivityTabView task={task} round={round} onCopyText={vi.fn()}
          activity={makeActivityState(allKinds.slice(0, count).map(item => ({ ...item, roundNumber: 2 })))} />
      </div>
    </div>
  );
  const view = render(pane(0));
  const split = view.container.firstElementChild as HTMLElement;
  split.getBoundingClientRect = () => new DOMRect(0, 100, 390, 700);
  split.firstElementChild!.getBoundingClientRect = () => new DOMRect(0, 950 - split.scrollTop, 390, 1400);
  view.rerender(pane(0, 2));
  expect(split.scrollTop).toBe(850);
  fireEvent.scroll(split); // The initial reveal also emits a scroll event.
  split.scrollTop = 500;
  if (manual) fireEvent.scroll(split);
  view.rerender(pane(1, 2));
  expect(split.scrollTop).toBe(manual ? 500 : 850);
  split.scrollTop = 990;
  view.rerender(pane(2, 2));
  expect(split.scrollTop).toBe(990);
});

it("keeps the reading anchor across incremental batches and counts only subsequent rows", () => {
  const frame = mockFrames();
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
  frame();
  frame();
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
  // Non-monotonic displayed times never reorder the list.
  expect([...rows].map((r) => r.dataset.seq)).toEqual(["0", "1", "2", "3", "4"]);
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
  selectFilter("errors");
  expect(screen.getByRole("button", { name: "Search Activity" })).toBe(trigger);
  fireEvent.click(trigger);
  expect(screen.getByRole("searchbox", { name: "Search Activity" })).toBeTruthy();
});

it("renders event order without inventing missing timestamps", () => {
  const view = render(
    <ActivityTabView task={makeTaskRecord("scrub")} activity={makeActivityState(allKinds)} onCopyText={vi.fn()} />,
  );
  const target = view.container.querySelector<HTMLElement>('[data-seq="1"]')!;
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
  expect(document.querySelectorAll(".activity-round-trace")).toHaveLength(2);
  expect(rows[1].closest(".activity-round-trace")).toBeNull();
});

it("folds history by time and reply, reveals search hits, and restores the original sections", () => {
  const task = makeTaskRecord("long", { rounds: emptyRoundStats({ observed: 9, settled: 8, current: 9 }) });
  const items = [8, 8, 9, 9].map((roundNumber, seq): ActivityItem => ({
    seq, roundNumber, kind: "message", data: { role: "assistant", text: `message ${seq}`, status: "completed" },
  }));
  const rounds = [8, 9].map(number => ({ number, taskId: task.id, startedAtMs: number * 60_000,
    endedAtMs: number === 9 ? null : number * 60_000 + 30_000, reason: number === 9 ? null : "idle" as const,
    knownSteps: 0, completedSteps: 0, requestId: null, hasResult: false, usage: null }));
  const view = render(<div className="detail-body"><ActivityTabView task={task} rounds={rounds}
    activity={makeActivityState(items)} onCopyText={vi.fn()} /></div>);
  const groups = () => [...view.container.querySelectorAll<HTMLDetailsElement>("details.activity-round-trace")];
  expect(groups().map(group => group.open)).toEqual([false, true]);
  const turn = view.container.querySelector(".activity-round-turn")!;
  expect(turn.textContent).toContain("message 1");
  expect(turn.textContent).toContain("30s");
  expect(turn.textContent).toContain("Round 8");
  fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "message 0" } });
  expect(groups().map(group => group.open)).toEqual([true]);
  expect(screen.getByRole("button", { name: /message 0/ })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Close search" }));
  expect(groups().map(group => group.open)).toEqual([false, true]);
  fireEvent.click(groups()[0].querySelector("summary")!);
  expect(groups()[0].open).toBe(true);
});

it("keeps a live section open when a new Round starts", () => {
  const items = [8, 8, 9, 10].map((roundNumber, seq): ActivityItem => ({
    seq, roundNumber, kind: "reasoning", data: { status: "completed" },
  }));
  const timeline = (observed: number) => <ActivityTabView task={makeTaskRecord("live", {
    rounds: emptyRoundStats({ observed, current: observed, settled: observed - 1 }),
  })} activity={makeActivityState(items.slice(0, observed - 6))} onCopyText={vi.fn()} />;
  const view = render(timeline(9));
  const groups = () => [...view.container.querySelectorAll<HTMLDetailsElement>("details.activity-round-trace")];
  expect(groups().map(group => group.open)).toEqual([false, true]);
  view.rerender(timeline(10));
  expect(groups().map(group => group.open)).toEqual([false, true, true]);
});

it("keeps bulk changes through a refresh and reopens the tail on Bottom", async () => {
  const items = [1, 2, 3].map((roundNumber, seq): ActivityItem => ({
    seq, roundNumber, kind: "message", data: { role: "assistant", text: `entry ${seq}`, status: "completed" },
  }));
  const task = makeTaskRecord("bulk-rounds", { rounds: emptyRoundStats({ observed: 3 }) });
  const timeline = () => <ActivityTabView task={task} activity={makeActivityState([...items])} onCopyText={vi.fn()} />;
  const view = render(timeline());
  const states = () => [...view.container.querySelectorAll<HTMLDetailsElement>(".activity-round-trace")].map(group => group.open);
  expect(states()).toEqual([false, false, true]);
  const first = view.container.querySelector(".activity-round-trace")!;
  const opened = new Promise<void>(resolve => first.addEventListener("toggle", () => resolve(), { once: true }));
  fireEvent.click(screen.getByRole("button", { name: "Expand all" }));
  expect(states()).toEqual([true, true, true]);
  await act(() => opened);
  expect(states()).toEqual([true, true, true]);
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
  selectFilter("errors");
  expect(port.scrollTop).toBe(0);
  port.scrollTop = 64;
  selectFilter("all");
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
  selectFilter("errors");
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
  expect(screen.queryByRole("combobox", { name: "Filter Activity" })).toBeNull();
  view.rerender(timeline([allKinds[0]]));
  expect(screen.getByRole("combobox", { name: "Filter Activity" })).toBeTruthy();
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
    const { container } = renderFinishedActivity("failed-background", items, items.length);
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

    expect(optionText("errors")).toContain("2");
    selectFilter("errors");
    expect(shownSeqs()).toEqual(["1", "4"]);
    expect(screen.getAllByRole("button", { name: "View surrounding records" })).toHaveLength(1);
    fireEvent.click(row(4)?.querySelector(".activity-toggle") as Element);
    expect(screen.getAllByRole("button", { name: "View surrounding records" })).toHaveLength(2);

    selectFilter("all");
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

    expect(optionText("errors")).toContain("0");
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
    const { container } = renderFinishedActivity("compact-reasoning", items, 4);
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
    expect(optionText("errors")).toContain("0");
    expect(optionText("edits")).toContain("0");

    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    const shownSeqs = (): string[] =>
      Array.from(container.querySelectorAll("li.activity-row"), (element) => element.getAttribute("data-seq") ?? "");
    fireEvent.change(search, { target: { value: "1.2s" } });
    expect(shownSeqs()).toEqual(["1"]);
    fireEvent.change(search, { target: { value: "SECRET_THINKING" } });
    expect(shownSeqs()).toEqual([]);
    fireEvent.change(search, { target: { value: "" } });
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
    expect(optionText("errors")).toContain("0");

    // A late system event arrives while more pages remain, then a late failed job.
    view.rerender(pane([message, unknown], true));
    expect(shownSeqs()).toEqual(["1", "2"]);
    expect(view.container.querySelector<HTMLElement>('li[data-seq="2"]')?.textContent).toContain(
      "system · task_progress",
    );
    selectFilter("errors");
    expect(screen.getByRole("status").textContent).toContain("No reported errors in loaded events.");
    expect(screen.getByRole("button", { name: "Load more records" })).toBeTruthy();

    view.rerender(pane([message, unknown, failed], false));
    expect(optionText("errors")).toContain("1");
    expect(shownSeqs()).toEqual(["4"]);
    expect(screen.queryByRole("button", { name: "Load more records" })).toBeNull();

    selectFilter("all");
    expect(shownSeqs()).toEqual(["1", "2", "4"]);
    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    fireEvent.change(search, { target: { value: "task_progress" } });
    expect(shownSeqs()).toEqual(["2"]);
    fireEvent.change(search, { target: { value: "Late failure" } });
    expect(shownSeqs()).toEqual(["4"]);
    fireEvent.change(search, { target: { value: "" } });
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
    const { container } = renderFinishedActivity("legacy-placeholders", items, items.length);
    const shownSeqs = (): string[] =>
      Array.from(
        container.querySelectorAll("li.activity-row"),
        (element) => element.getAttribute("data-seq") ?? "",
      );

    expect(shownSeqs()).toEqual(["1", "3"]);
    expect(optionText("key")).toContain("Key Milestones");
    expect(optionText("errors")).toContain("0");

    selectFilter("key");
    expect(shownSeqs()).toEqual(["1", "3"]);
    selectFilter("all");

    fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    fireEvent.change(search, { target: { value: "kept" } });
    expect(shownSeqs()).toEqual(["1"]);
    fireEvent.change(search, { target: { value: "answer" } });
    expect(shownSeqs()).toEqual(["3"]);
    fireEvent.change(search, { target: { value: "" } });
    expect(shownSeqs()).toEqual(["1", "3"]);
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
    expect(screen.queryByRole("combobox", { name: "Filter Activity" })).toBeNull();
  });

  it("selects and expands a real row after hidden legacy placeholders", () => {
    const frame = mockFrames();
    const scroll = mockScrollIntoView();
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

    frame();
    expect(scroll).toHaveBeenCalledOnce();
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
  expect(filterSelect(view.container).value).toBe("key");
  expect(view.getByText("Read 2 files").closest("details")?.open).toBe(false);
  expect(view.queryByLabelText("Jump to 1 error")).toBeNull();
  selectFilter("errors", view.container);
  expect(document.activeElement?.closest("[data-seq]")?.getAttribute("data-seq")).toBe("1");
  expect(view.container.querySelector('[data-seq="1"]')).toBeTruthy();
  selectFilter("all", view.container);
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
  selectFilter("errors", view.container);
  view.rerender(show(1));
  expect(filterSelect(view.container).value).toBe("all");
  expect(view.getByLabelText("Bottom").getAttribute("data-following")).toBeNull();
  selectFilter("key", view.container);
  view.rerender(show());
  expect(filterSelect(view.container).value).toBe("errors");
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
  expect(filterSelect(view.container).value).toBe("all");
  expect(document.activeElement).toBe(row());
  fireEvent.click(view.getByRole("button", { name: "Back to errors" }));
  expect(filterSelect(view.container).value).toBe("errors");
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
  expect(view.queryByText("Timing")).toBeNull();
  selectFilter("errors", view.container);
  fireEvent.click(view.getByRole("button", { name: "Tool calls by duration" }));
  const ranked = await screen.findAllByRole("menuitem");
  expect(ranked.map(row => row.getAttribute("data-tool"))).toEqual(["3", "2", "1"]);
  expect(ranked[0].hasAttribute("data-error")).toBe(true);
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
  selectFilter("edits", view.container);
  expect(rows()).toEqual(["1"]);
  expect(view.container.querySelector(".log-tool")?.textContent).toBe("NativePatch");
  selectFilter("all", view.container);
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

it("ranks all measured tools on demand, including zero, without reordering the timeline", async () => {
  const items: ActivityItem[] = [0, 40, 60, 20, 40, 10, 30, null].map((durationMs, seq) => ({ seq, kind: "toolCall",
    data: { name: "Bash", durationMs, status: "completed" } }));
  const view = render(<Timeline task={makeTaskRecord("timing-range", { activityCount: items.length })}
    activity={makeActivityState(items)} onCopyText={vi.fn()} />);
  selectFilter("tools", view.container);
  fireEvent.click(view.getByRole("button", { name: "Tool calls by duration" }));
  const tools = await screen.findAllByRole("menuitem");
  expect(tools.map(row => row.dataset.tool)).toEqual(["2", "1", "4", "6", "3", "5", "0"]);
  fireEvent.click(view.getByRole("menuitem", { name: /Jump to Bash #0/ }));
  expect(view.container.querySelector('[data-seq="0"]')?.getAttribute("aria-current")).toBe("true");
  expect(filterSelect(view.container).value).toBe("all");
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
  expect(optionText("all", view.container)).toContain("(2)");
  expect(optionText("errors", view.container)).toContain("(1)");
  expect(view.container.querySelector('[data-seq="2"][data-native-child]')).toBeNull();
  expect(view.container.querySelector('[data-seq="4"][data-native-child]')).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Search Activity" }));
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "cargo test" } });
  expect(screen.getByText("No match in 2 entries.")).toBeTruthy();
  view.rerender(show(activity, 3));
  expect(screen.getByText("No activity attributed to Round 3.")).toBeTruthy();
  view.rerender(show(activity));
  expect(optionText("all", view.container)).toContain("(4)");
});

it("never synthesizes an event time, duration or idle interval in Waterfall", () => {
  const items: ActivityItem[] = [
    { seq: 1, kind: "reasoning", timestampMs: 20_000, data: { status: "completed" } },
    { seq: 3, kind: "toolCall", timestampMs: -1, receivedAtMs: 50_000,
      data: { name: "Read", status: "completed", durationMs: 42 } },
    { seq: 6, kind: "message", data: { role: "user", status: "completed", text: "Continue" } },
    { seq: 8, kind: "toolCall", timestampMs: 0, data: { name: "Run", status: "completed", durationMs: 0 } },
    { seq: 9, kind: "toolCall", timestampMs: 5_000, data: { name: "Edit", status: "completed", durationMs: 2_000 } },
  ];
  const view = renderFinishedActivity("waterfall", items, items.length);
  fireEvent.click(screen.getByRole("button", { name: "Waterfall" }));
  const list = screen.getByRole("listbox", { name: "Execution spans" });
  const rows = within(list).getAllByRole("option");
  expect(rows.map(row => row.querySelector<HTMLElement>(".log-time")?.dataset.timeSource))
    .toEqual(["source", "receipt", "sequence", "source", "source"]);
  expect(rows[0].textContent).toContain("Native");
  expect(rows[0].querySelector(".activity-wf-point")).toBeTruthy();
  expect(rows[1].textContent).toContain("Hub");
  expect(rows[1].textContent).toContain("42ms");
  expect(rows[2].textContent).toContain("#006");
  expect(rows[3].textContent).toContain("0ms");
  expect(list.querySelectorAll(".activity-wf-track i")).toHaveLength(1);
  expect(rows[4].querySelector("i")?.style.left).toBe("25%");
  expect(rows[4].querySelector("i")?.style.width).toBe("10%");
  expect(list.textContent).not.toContain("idle");
  fireEvent.click(rows[2]);
  expect(screen.getByText(/Sequence only/)).toBeTruthy();
  expect(screen.getByText("Duration unknown")).toBeTruthy();
  const corrected: ActivityItem = { seq: 6, kind: "reasoning", timestampMs: 6_000, data: { status: "completed", durationMs: 700 } };
  view.rerender(<ActivityTabView task={makeTaskRecord("waterfall", { status: "finished", activityCount: items.length })}
    activity={makeActivityState(items.map(i => i.seq === 6 ? corrected : i))} onCopyText={vi.fn()} />);
  expect(rows[2].getAttribute("aria-selected")).toBe("true");
  expect(screen.getByText("Took 700ms")).toBeTruthy();
});

it("keeps one tab stop in Waterfall and moves selection with unmodified navigation keys", () => {
  const items: ActivityItem[] = [2, 7, 9].map(seq => ({ seq, kind: "output", data: { text: `output ${seq}` } }));
  renderFinishedActivity("waterfall", items, items.length);
  fireEvent.click(screen.getByRole("button", { name: "Waterfall" }));
  const rows = within(screen.getByRole("listbox", { name: "Execution spans" })).getAllByRole("option");
  expect(rows.map(row => row.tabIndex)).toEqual([0, -1, -1]);
  for (const [key, from, to] of [["ArrowDown", 0, 1], ["End", 1, 2], ["ArrowUp", 2, 1], ["Home", 1, 0]] as const) {
    fireEvent.keyDown(rows[from], { key });
    expect(document.activeElement).toBe(rows[to]);
    expect(rows[to].getAttribute("aria-selected")).toBe("true");
    expect(rows.filter(row => row.tabIndex === 0)).toEqual([rows[to]]);
  }
  fireEvent.keyDown(rows[0], { key: "ArrowDown", metaKey: true });
  expect(document.activeElement).toBe(rows[0]);
});

it("bounds Waterfall rows and preserves sparse sequence selection through zoom and keyboard jumps", () => {
  const items: ActivityItem[] = Array.from({ length: 1201 }, (_, i) => ({
    seq: i * 3, kind: "output", data: { text: `message ${i}` },
  }));
  const copy = vi.fn();
  const view = render(<ActivityWaterfall items={items} onCopyText={copy} onLocateInStream={vi.fn()} />);
  const rows = () => view.container.querySelectorAll<HTMLButtonElement>(".activity-wf-row");
  expect(rows()).toHaveLength(100);
  fireEvent.click(view.getByRole("button", { name: "Next spans" }));
  expect(rows()[0].getAttribute("aria-posinset")).toBe("101");
  fireEvent.click(view.getByRole("button", { name: "Zoom to 20 spans" }));
  expect(rows()).toHaveLength(20);
  fireEvent.keyDown(rows()[0], { key: "End" });
  expect(rows()).toHaveLength(1);
  expect(document.activeElement).toBe(rows()[0]);
  expect(rows()[0].getAttribute("aria-setsize")).toBe("1201");
  expect(view.container.querySelector(".activity-wf-inspector-head")?.textContent).toContain("#3600");
  fireEvent.click(view.getByRole("button", { name: "Copy output" }));
  expect(copy).toHaveBeenCalledWith("Activity output", "message 1200");
  expect(view.container.querySelector(".activity-wf-track")?.childElementCount).toBe(0);
  fireEvent.keyDown(rows()[0], { key: "Home" });
  expect(rows()[0].getAttribute("aria-posinset")).toBe("1");
});

describe("ActivityTabView memoized entry", () => {
  it("skips re-rendering the timeline when an unrelated parent render passes unchanged props", () => {
    let reads = 0;
    const base = makeTaskRecord("memo-activity", { status: "finished", activityCount: 3 });
    const task = Object.defineProperty(base, "activityCount", {
      enumerable: true,
      configurable: true,
      get: () => {
        reads += 1;
        return 3;
      },
    });
    const activity = makeActivityState(allKinds.slice(0, 3));
    const onCopyText = vi.fn();
    function Probe({ tick }: { tick: number }) {
      return <div data-tick={tick}>
        <ActivityUiCacheProvider>
          <Timeline task={task} activity={activity} onCopyText={onCopyText} initialFilter="all" />
        </ActivityUiCacheProvider>
      </div>;
    }
    const view = render(<Probe tick={0} />);
    expect(screen.getAllByRole("listitem").length).toBeGreaterThan(0);
    reads = 0;
    view.rerender(<Probe tick={1} />);
    // The inner timeline reads task.activityCount while rendering; a memo bailout leaves it at zero.
    expect(reads).toBe(0);
    // A changed prop still commits and renders the new state.
    view.rerender(<Probe tick={2} />);
    view.rerender(<ActivityUiCacheProvider>
      <Timeline task={task} activity={makeActivityState(allKinds.slice(0, 2))} onCopyText={onCopyText} initialFilter="all" />
    </ActivityUiCacheProvider>);
    expect(reads).toBeGreaterThan(0);
  });

  it("keeps the timeline mounted when only an equivalent empty round list is passed", () => {
    const task = makeTaskRecord("memo-rounds", { status: "finished", activityCount: 1 });
    const activity = makeActivityState([allKinds[0]]);
    const onCopyText = vi.fn();
    const view = render(<ActivityUiCacheProvider><Timeline task={task} activity={activity} onCopyText={onCopyText} initialFilter="all" /></ActivityUiCacheProvider>);
    expect(screen.getByText("Planning the patch")).toBeTruthy();
    view.rerender(<ActivityUiCacheProvider><Timeline task={task} activity={activity} rounds={[]} onCopyText={onCopyText} initialFilter="all" /></ActivityUiCacheProvider>);
    expect(screen.getByText("Planning the patch")).toBeTruthy();
  });

  it("re-renders when the activity state or task changes", () => {
    const task = makeTaskRecord("memo-change", { status: "running", activityCount: 1 });
    const first = makeActivityState([allKinds[0]]);
    const second = makeActivityState([allKinds[0], allKinds[1]]);
    const view = render(<ActivityUiCacheProvider><Timeline task={task} activity={first} onCopyText={vi.fn()} initialFilter="all" /></ActivityUiCacheProvider>);
    expect(screen.getByText("Planning the patch")).toBeTruthy();
    view.rerender(<ActivityUiCacheProvider><Timeline task={task} activity={second} onCopyText={vi.fn()} initialFilter="all" /></ActivityUiCacheProvider>);
    expect(screen.getByText(/cargo test/)).toBeTruthy();
  });
});
