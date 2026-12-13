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

/** One item per Activity kind, exercising every typed payload the UI must render. */
const allKinds: readonly ActivityItem[] = [
  {
    seq: 0,
    kind: "message",
    data: { role: "assistant", status: "completed", text: "Planning the patch" },
  },
  {
    seq: 1,
    kind: "command",
    data: {
      status: "completed",
      command: "cargo test",
      output: "test failed: exit 101",
      exitCode: 101,
      isError: true,
    },
  },
  {
    seq: 2,
    kind: "error",
    data: { text: "Model rate limit exceeded\nRetry after 30s" },
  },
  {
    seq: 3,
    kind: "notification",
    data: {
      text: "Published code change",
      provider: "github",
      identifier: "pr-1",
      url: "https://example.com/pr/1",
    },
  },
  {
    seq: 4,
    kind: "reasoning",
    data: { status: "completed", durationMs: 1200 },
  },
  {
    seq: 5,
    kind: "fileRead",
    data: { status: "completed", path: "src/main.rs", startLine: 10, lineLimit: 20 },
  },
  {
    seq: 6,
    kind: "fileChange",
    data: {
      status: "completed",
      files: [
        { path: "src/config.rs", action: "modify", addedLines: 12, deletedLines: 3 },
        { path: "src/main.rs", action: "modify", addedLines: null, deletedLines: null },
      ],
    },
  },
  {
    seq: 7,
    kind: "toolCall",
    data: { status: "completed", name: "WebFetch", output: "ok" },
  },
  {
    seq: 8,
    kind: "backgroundTask",
    data: { taskId: "task-1", status: "running", description: "Building" },
  },
  {
    seq: 9,
    kind: "lifecycle",
    data: { scope: "session", phase: "start" },
  },
  {
    seq: 10,
    kind: "unknown",
    sourceType: "new_event",
    data: { count: 2 },
  },
];

describe("ActivityTabView typed-kind support and raw archive download", () => {
  it("shows a single loading, empty or error message before a Task has a run", () => {
    const task = makeTaskRecord("draft-empty", { status: "draft", activityCount: 0 });
    const state = makeActivityState([]);
    const timeline = (activity: typeof state) => <ActivityTabView task={task} activity={activity} onCopyText={vi.fn()} hideTelemetry />;
    const view = render(timeline({ ...state, awaitingFirstPage: true }));
    expect(screen.getByRole("status").textContent).toBe("Loading Activity…");
    expect(screen.queryByText(/No Activity captured|No claim or run/)).toBeNull();
    view.rerender(timeline(state));
    expect(screen.getByRole("status").textContent).toBe("No Activity captured yet.");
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
      <ActivityTabView
        task={task}
        activity={makeActivityState(allKinds)}
        onCopyText={vi.fn()}
        hideTelemetry
      />,
    );

    // Loaded count stays passive without an error alarm; Errors filter carries the count (2).
    expect(container.querySelector(".activity-count")?.textContent).toContain(`${allKinds.length}/${allKinds.length}`);
    expect(
      within(screen.getByRole("group", { name: "Filter Activity" }))
        .getByRole("button", { name: /^Errors/ }).textContent,
    ).toContain("2");

    for (const item of allKinds) {
      const row = container.querySelector<HTMLElement>(`li[data-seq="${item.seq}"]`);
      expect(row, `row for seq ${item.seq}`).not.toBeNull();
      expect(row?.getAttribute("data-kind")).toBe(item.kind);
    }

    // Collapsed Harness error row shows the first line of its text, not a generic missing-output note.
    const harnessErrorRow = container.querySelector<HTMLElement>('li[data-seq="2"]');
    expect(harnessErrorRow?.getAttribute("data-error")).toBe("true");
    expect(harnessErrorRow?.textContent).toContain("Harness error");
    expect(harnessErrorRow?.textContent).toContain("Model rate limit exceeded");
    expect(harnessErrorRow?.textContent).not.toContain("Output not recorded");

    // A non-zero exit stays on its command row.
    const commandRow = container.querySelector<HTMLElement>('li[data-seq="1"]');
    expect(commandRow?.getAttribute("data-error")).toBe("true");
    expect(commandRow?.textContent).toContain("Tool reported error");

    const filters = within(screen.getByRole("group", { name: "Filter Activity" }));
    const shownSeqs = (): string[] =>
      Array.from(
        container.querySelectorAll("li.activity-row"),
        (element) => element.getAttribute("data-seq") ?? "",
      );

    // Errors keeps the failed command and the Harness error.
    fireEvent.click(filters.getByRole("button", { name: /^Errors/ }));
    expect(filters.getByRole("button", { name: "All" }).getAttribute("aria-pressed")).toBe("false");
    expect(filters.getAllByRole("button", { pressed: true })).toEqual([filters.getByRole("button", { name: /^Errors/ })]);
    expect(shownSeqs()).toEqual(["1", "2"]);

    // Tools is the shared command/fileRead/fileChange/toolCall bucket.
    fireEvent.click(filters.getByRole("button", { name: "Tools" }));
    expect(shownSeqs()).toEqual(["1", "5", "6", "7"]);
    // The count is the actual filtered rows over the full captured total.
    expect(container.querySelector(".activity-count")?.textContent).toBe(
      `4/${allKinds.length}`,
    );

    // Msgs keeps only actual message content.
    fireEvent.click(filters.getByRole("button", { name: "Msgs" }));
    expect(shownSeqs()).toEqual(["0"]);

    // The compact toolbar exposes exactly All / Errors / Tools / Msgs.
    const filterNames = within(screen.getByRole("group", { name: "Filter Activity" }))
      .getAllByRole("button")
      .map((button) => button.textContent?.replace(/\d+/g, "").trim());
    expect(filterNames).toEqual(["All", "Errors", "Tools", "Msgs"]);
    expect(filters.queryByRole("button", { name: "Notifications" })).toBeNull();
  });

  it("opens the full-width search field from the compact search icon", () => {
    const task = makeTaskRecord("task-search-open", {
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

    expect(screen.queryByRole("searchbox", { name: "Search Activity" })).toBeNull();
    const trigger = screen.getByRole("button", { name: "More Activity actions" });
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("menuitem", { name: "Search Activity" }));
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
    expect(screen.getByRole("button", { name: "More Activity actions" })).toBeTruthy();
  });

  it("searches typed fields such as command text, file paths, and background task names", () => {
    const task = makeTaskRecord("task-search", {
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
    fireEvent.click(screen.getByRole("button", { name: "More Activity actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Search Activity" }));
    const search = screen.getByRole("searchbox", { name: "Search Activity" });
    const shownSeqs = (): string[] =>
      Array.from(
        container.querySelectorAll("li.activity-row"),
        (element) => element.getAttribute("data-seq") ?? "",
      );

    fireEvent.change(search, { target: { value: "cargo" } });
    expect(shownSeqs()).toEqual(["1"]);
    expect(container.querySelector(".activity-count")?.textContent).toBe(
      `1/${allKinds.length}`,
    );

    fireEvent.change(search, { target: { value: "src/config.rs" } });
    expect(shownSeqs()).toEqual(["6"]);

    fireEvent.change(search, { target: { value: "Building" } });
    expect(shownSeqs()).toEqual(["8"]);
  });

  it("shows evidence-based file counts and distinguishes zero from unknown", () => {
    const items: ActivityItem[] = [
      {
        seq: 0,
        kind: "fileChange",
        data: {
          status: "completed",
          files: [
            { path: "empty.txt", action: "create", addedLines: 0, deletedLines: 0 },
            { path: "src/config.rs", action: "modify", addedLines: 12, deletedLines: 3 },
            { path: "binary.bin", action: "modify", addedLines: null, deletedLines: null },
          ],
        },
      },
    ];
    const task = makeTaskRecord("task-counts", {
      status: "finished",
      activityCount: 1,
    });
    const { container } = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(items)}
        onCopyText={vi.fn()}
        hideTelemetry
      />,
    );
    const row = container.querySelector<HTMLElement>('li[data-seq="0"]');
    expect(row).not.toBeNull();
    fireEvent.click(within(row as HTMLElement).getByRole("button"));
    expect(row?.textContent).toContain("0");
    expect(row?.textContent).toContain("+12");
    expect(row?.textContent).toContain("-3");
    expect(row?.textContent).toContain("—");
  });

  it("groups consecutive reasoning events into a collapsible row while keeping individual items accessible", () => {
    const items: ActivityItem[] = [
      { seq: 0, kind: "reasoning", data: { status: "completed" } },
      { seq: 1, kind: "reasoning", data: { status: "completed" } },
      { seq: 2, kind: "command", data: { status: "completed", command: "ls" } },
    ];
    const task = makeTaskRecord("task-reasoning", {
      status: "finished",
      activityCount: 3,
    });
    const { container } = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(items)}
        onCopyText={vi.fn()}
        hideTelemetry
      />,
    );
    const topLevel = container.querySelectorAll(".activity-list > li");
    expect(topLevel).toHaveLength(2);
    expect(container.querySelector(".activity-reasoning-group")?.textContent).toContain(
      "2 empty reasoning steps",
    );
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
    expect(row?.textContent).toContain(
      "No reasoning text or provider display summary was supplied",
    );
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
      <ActivityTabView
        task={task}
        activity={makeActivityState(items)}
        onCopyText={vi.fn()}
        hideTelemetry
      />,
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

  it("surfaces jumps and offers bulk expansion and raw archive actions in the menu", () => {
    const task = makeTaskRecord("task-icon-actions", {
      status: "finished",
      activityCount: allKinds.length,
    });
    const onOpenLastMessage = vi.fn();
    const onDownloadArchive = vi.fn();
    const { container } = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(allKinds)}
        onCopyText={vi.fn()}
        onOpenLastMessage={onOpenLastMessage}
        onDownloadArchive={onDownloadArchive}
        hideTelemetry
      />,
    );

    for (const name of ["More Activity actions"]) {
      const button = screen.getByRole("button", { name });
      expect(button.classList.contains("activity-util-icon")).toBe(true);
      expect(button.querySelector("svg")).not.toBeNull();
    }
    expect(container.querySelector(".activity-toolbar-utilities")).not.toBeNull();
    expect(screen.getByRole("button", { name: "Top" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Bottom" })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "More Activity actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Last message" }));
    expect(onOpenLastMessage).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "More Activity actions" }));
    expect(screen.getByRole("menuitem", { name: /Expand all/ })).toBeTruthy();
    expect(screen.getByRole("menuitem", { name: /Collapse all/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("menuitem", { name: /Download raw logs/ }));
    expect(onDownloadArchive).toHaveBeenCalledTimes(1);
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
      { seq: 3, kind: "command", data: { status: "completed", command: "ls" } },
    ];
    const task = makeTaskRecord("task-reasoning-forms", {
      status: "finished",
      activityCount: 4,
    });
    const { container } = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(items)}
        onCopyText={vi.fn()}
        hideTelemetry
      />,
    );

    // Only the two consecutive empty blocks collapse; the supplied summary
    // keeps its own row and all three observations remain in order.
    expect(container.querySelector(".activity-reasoning-group")?.textContent).toContain(
      "2 empty reasoning steps",
    );
    expect(container.querySelectorAll(".activity-reasoning-group")).toHaveLength(1);

    const supplied = container.querySelector<HTMLElement>('li[data-seq="0"]');
    expect(supplied?.closest(".activity-reasoning-group")).toBeNull();
    expect(supplied?.textContent).toContain("Inspecting the configuration");
    expect(supplied?.textContent).not.toContain("No summary supplied");

    const metadataOnly = container.querySelector<HTMLElement>('li[data-seq="1"]');
    expect(metadataOnly?.textContent).toContain("No summary supplied · 1.2s · ~40 tokens");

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
    expect(metadataOnly?.textContent).toContain("~40 tokens");
    expect(metadataOnly?.textContent).toContain(
      "No reasoning text or provider display summary was supplied",
    );

    fireEvent.click(rawOnly?.querySelector(".activity-toggle") as Element);
    expect(rawOnly?.textContent).toContain(
      "No reasoning text or provider display summary was supplied",
    );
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
      status: "dispatched",
      activityCount: 2,
    });
    const { container } = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(items)}
        onCopyText={vi.fn()}
        hideTelemetry
      />,
    );

    // Nonempty reasoning is never collapsed: both blocks render as their own rows.
    expect(container.querySelector(".activity-reasoning-group")).toBeNull();
    const withBoth = container.querySelector<HTMLElement>('li[data-seq="0"]');
    expect(withBoth?.textContent).toContain("Synthetic provider summary");
    fireEvent.click(withBoth?.querySelector(".activity-toggle") as Element);
    expect(withBoth?.textContent).toContain("Provider display summary");
    expect(withBoth?.textContent).toContain("Emitted thinking");
    expect(withBoth?.querySelector(".activity-reasoning-summary")?.textContent).toBe(
      "Synthetic provider summary",
    );
    expect(withBoth?.querySelector(".activity-reasoning-text")?.textContent).toBe(
      "SENTINEL-THINKING-BODY",
    );

    const textOnly = container.querySelector<HTMLElement>('li[data-seq="1"]');
    expect(textOnly?.textContent).toContain("TEXT-ONLY-SENTINEL");
    fireEvent.click(textOnly?.querySelector(".activity-toggle") as Element);
    expect(textOnly?.querySelector(".activity-reasoning-summary")).toBeNull();
    expect(textOnly?.querySelector(".activity-reasoning-text")?.textContent).toBe(
      "TEXT-ONLY-SENTINEL",
    );
  });

  it("treats a blank reasoning summary as absent and never invents reasoning content", () => {
    const items: ActivityItem[] = [
      {
        seq: 0,
        kind: "reasoning",
        data: { status: "completed", text: "   ", displaySummary: "   " },
      },
      { seq: 1, kind: "command", data: { status: "completed", command: "ls" } },
    ];
    const task = makeTaskRecord("task-reasoning-blank", {
      status: "finished",
      activityCount: 2,
    });
    const { container } = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(items)}
        onCopyText={vi.fn()}
        hideTelemetry
      />,
    );
    const row = container.querySelector<HTMLElement>('li[data-seq="0"]');
    expect(row?.textContent).toContain("No summary supplied");
    fireEvent.click(row?.querySelector(".activity-toggle") as Element);
    expect(row?.querySelector(".activity-reasoning-summary")).toBeNull();
    expect(row?.textContent).toContain(
      "No reasoning text or provider display summary was supplied",
    );
  });

  it("renders no reasoning row when the Harness reported no reasoning block", () => {
    const items: ActivityItem[] = [
      { seq: 0, kind: "message", data: { role: "assistant", status: "completed", text: "Done" } },
      { seq: 1, kind: "command", data: { status: "completed", command: "ls" } },
    ];
    const task = makeTaskRecord("task-no-reasoning", {
      status: "finished",
      activityCount: 2,
    });
    const { container } = render(
      <ActivityTabView
        task={task}
        activity={makeActivityState(items)}
        onCopyText={vi.fn()}
        hideTelemetry
      />,
    );
    expect(container.querySelector('[data-kind="reasoning"]')).toBeNull();
    expect(container.textContent).not.toContain("No summary supplied");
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
        archiveNotice="No raw log archive is available (not uploaded yet or expired)."
        hideTelemetry
      />,
    );

    const trigger = screen.getByRole("button", { name: "More Activity actions" });
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("menuitem", { name: /Download raw logs/ }));
    expect(onDownloadArchive).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status").textContent).toContain("No raw log archive is available");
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

it("keeps the reading anchor across incremental batches and counts only subsequent rows", async () => {
  const task = makeTaskRecord("paged-reader", { activityCount: 6 });
  const pane = (count: number) => (
    <div className="detail-body">
      <ActivityTabView task={task} hideTelemetry onCopyText={vi.fn()}
        activity={{ ...makeActivityState(allKinds.slice(0, count)), hasMore: count < 6 }} />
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
  await act(async () => { await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))); });
  expect(body.scrollTo).not.toHaveBeenCalled();
  expect(body.scrollTop).toBe(120);
  fireEvent.click(screen.getByText("4 new events ↓"));
  expect(body.scrollTo).toHaveBeenCalledWith({ top: 1200, behavior: "auto" });
});

it("renders Assistant Markdown, copy icon and a stable event clock on expansion", async () => {
  const item: ActivityItem = { seq: 1, timestampMs: 1234, kind: "message", data: {
    role: "assistant", status: "completed", text: "## Delivered\n\n**Done** https://example.com",
  } };
  const { container } = render(<ActivityTabView task={makeTaskRecord("timestamp")} hideTelemetry
    activity={makeActivityState([item])} onCopyText={vi.fn()} />);
  const clock = container.querySelector("time");
  expect(clock?.dateTime).toBe(new Date(1234).toISOString());
  expect(container.querySelector(".activity-controls .activity-spark")).toBeTruthy();
  fireEvent.click(container.querySelector(".activity-toggle")!);
  expect(await screen.findByRole("heading", { name: "Delivered" })).toBeTruthy();
  expect(screen.getByRole("link").getAttribute("href")).toContain("example.com");
  expect(screen.getByTitle("Copy message").querySelector("svg")).toBeTruthy();
  expect(container.querySelector("time")).toBe(clock);
});
