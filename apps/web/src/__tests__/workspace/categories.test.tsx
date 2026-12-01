/**
 * Category scope across Board, List, status counts, Inspector, and the shared
 * picker. Task Tree category ownership, multi-root layout, and mobile operation
 * are asserted through the real workspace shell.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary } from "../../api/types";
import { stubColorScheme } from "../support/appearance";
import {
  buildSnapshot,
  progressSteps,
  taskRecord,
  taskSummary,
  trustSettings,
  workerRecord,
} from "../support/fixtures";
import { idleEventStream, jsonResponse, stubFetch } from "../support/hub";
import {
  appBar,
  connectWorkspace,
  installWorkspaceHub,
  openBoard,
  openList,
  resetWorkspaceTest,
} from "../support/workspace";

function summary(
  overrides: Partial<SnapshotTaskSummary> & { id: string },
): SnapshotTaskSummary {
  return taskSummary(overrides);
}

function stubCategorySnapshot(
  tasks: readonly SnapshotTaskSummary[],
  /** The Harness's ordered steps keyed by Task, for Task detail reads. */
  stepsByTask: ReadonlyMap<string, ReturnType<typeof progressSteps>> = new Map(),
): void {
  const byId = new Map(tasks.map((task) => [task.id, task]));
  stubFetch((url) => {
    const path = url.replace(/^https?:\/\/[^/]+/, "");
    if (path.startsWith("/v1/events")) {
      return idleEventStream();
    }
    if (path.startsWith("/v1/snapshot")) {
      return jsonResponse({
        ...buildSnapshot(),
        tasks,
        totalTasks: tasks.length,
        tasksTruncated: false,
      });
    }
    if (path.startsWith("/v1/settings/security-trust")) {
      return jsonResponse(trustSettings());
    }
    if (path.startsWith("/v1/capabilities")) {
      return jsonResponse({ capabilities: [] });
    }
    if (path.startsWith("/v1/workers")) {
      return jsonResponse({ workers: [workerRecord()] });
    }

    const [pathname] = path.split("?");
    const treeMatch = /^\/v1\/tasks\/([^/]+)\/tree$/.exec(pathname);
    if (treeMatch !== null) {
      const id = decodeURIComponent(treeMatch[1]);
      const task = byId.get(id);
      if (!task) {
        return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
      }
      return jsonResponse({
        rootTaskId: task.rootTaskId,
        tasks: [taskRecord(task, stepsByTask.get(task.id) ?? null)],
        related: [],
        relatedTruncated: false,
        truncated: false,
      });
    }

    const activityMatch = /^\/v1\/tasks\/([^/]+)\/activity$/.exec(pathname);
    if (activityMatch !== null) {
      return jsonResponse({
        taskId: decodeURIComponent(activityMatch[1]),
        items: [],
        nextSeq: null,
        truncated: false,
      });
    }

    const taskMatch = /^\/v1\/tasks\/([^/]+)$/.exec(pathname);
    if (taskMatch !== null) {
      const task = byId.get(decodeURIComponent(taskMatch[1]));
      if (!task) {
        return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
      }
      return jsonResponse({
        task: taskRecord(task, stepsByTask.get(task.id) ?? null),
        summary: null,
        related: [],
      });
    }

    return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
  });
}

function categoryTrigger(label: RegExp = /category:/i): HTMLElement {
  /* One unified control bar now owns the only CategoryPicker. */
  return within(screen.getByRole("toolbar", { name: /filters and view controls/i })).getByRole(
    "button",
    { name: label },
  );
}

async function chooseCategory(name: string): Promise<void> {
  fireEvent.click(categoryTrigger());
  const menu = await screen.findByRole("menu", { name: "Task category" });
  fireEvent.click(within(menu).getByRole("menuitemradio", { name: new RegExp(`^${name},`) }));
  await waitFor(() => {
    expect(screen.queryByRole("menu", { name: "Task category" })).toBeNull();
  });
}

const G1 = summary({
  id: "g1",
  title: "General root",
  status: "dispatched",
  subtree: { total: 2, held: 1, queued: 0, dispatched: 1, finished: 0, cancelled: 0 },
});
const GC1 = summary({
  id: "gc1",
  title: "Child handoff",
  parentTaskId: "g1",
  rootTaskId: "g1",
  depth: 2,
  status: "held",
  category: "docs",
});
const G2 = summary({
  id: "g2",
  title: "Second general root",
  status: "finished",
  subtree: { total: 2, held: 0, queued: 1, dispatched: 0, finished: 1, cancelled: 0 },
});
const GC2 = summary({
  id: "gc2",
  title: "Second general child",
  parentTaskId: "g2",
  rootTaskId: "g2",
  depth: 2,
  status: "queued",
});
const R1 = summary({
  id: "r1",
  title: "Release root",
  category: "release",
  status: "queued",
  subtree: { total: 2, held: 0, queued: 2, dispatched: 0, finished: 0, cancelled: 0 },
});
const RC1 = summary({
  id: "rc1",
  title: "Release child",
  parentTaskId: "r1",
  rootTaskId: "r1",
  depth: 2,
  category: "release",
  status: "queued",
});

beforeEach(installWorkspaceHub);
afterEach(resetWorkspaceTest);

describe("Category workspace scope", () => {
  it("defaults to general, uses Root category over a child's own category, and scopes counts", async () => {
    stubCategorySnapshot([G1, GC1, R1]);
    await connectWorkspace();

    expect(categoryTrigger()).toHaveTextContent("general");
    expect(categoryTrigger()).toHaveTextContent("2");
    const rootCard = document.querySelector('.atlas-node[data-task-id="g1"]');
    expect(rootCard).not.toBeNull();
    expect(rootCard?.querySelector(".atlas-node-chip")).toBeNull();
    expect(document.querySelectorAll(".atlas-node-chip")).toHaveLength(0);
    expect(document.querySelector('.atlas-node[data-task-id="gc1"]')).not.toBeNull();
    expect(document.querySelector('.atlas-node[data-task-id="r1"]')).toBeNull();

    const statusBar = document.querySelector(".status-bar") as HTMLElement;
    expect(statusBar).toHaveTextContent("2 tasks");
    expect(within(statusBar).getByRole("button", { name: /^held\b/i })).toHaveTextContent("1");
    expect(
      within(statusBar).getByRole("button", { name: /^dispatched\b/i }),
    ).toHaveTextContent("1");

    fireEvent.keyDown(document, { key: "k", ctrlKey: true });
    const palette = await screen.findByRole("dialog", { name: /command palette/i });
    fireEvent.change(within(palette).getByRole("textbox"), {
      target: { value: "general" },
    });
    expect(
      within(palette).getByRole("option", { name: /child handoff/i }),
    ).toBeInTheDocument();
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: /command palette/i })).toBeNull();
    });

    expect(document.querySelector(".atlas-group-header")).toBeNull();
    expect(document.body).not.toHaveTextContent("TASK GROUP");
  });

  it("reports one relationship count on Board and List alike, and narrows it under a filter", async () => {
    stubCategorySnapshot([G1, GC1, R1, RC1]);
    await connectWorkspace();
    await chooseCategory("release");

    // release: r1 → rc1 is the only edge in scope.
    const statusBar = document.querySelector(".status-bar") as HTMLElement;
    expect(statusBar).toHaveTextContent("2 tasks · 1 relations");

    openList();
    // Leaving the Board must not freeze the number on the last Board frame.
    expect(statusBar).toHaveTextContent("2 tasks · 1 relations");
    expect(statusBar).toHaveTextContent("relations");

    await openBoard();
    await chooseCategory("general");
    // general: g1 → gc1.
    expect(statusBar).toHaveTextContent("2 tasks · 1 relations");

    // A filter narrows both the Task total and the relations to the visible set.
    fireEvent.click(within(statusBar).getByRole("button", { name: /^held\b/i }));
    await waitFor(() => {
      expect(statusBar).toHaveTextContent("1 / 2 tasks · 0 relations");
    });
  });

  it("adds an All Tasks scope that spans every category", async () => {
    stubCategorySnapshot([G1, GC1, R1, RC1]);
    await connectWorkspace();
    /* The default Active perspective hides terminal Tasks; widen it so every
       fixture is loaded before asserting on category scoping. */
    fireEvent.click(screen.getByRole("button", { name: /^all\b/i }));
    await chooseCategory("release");
    expect(document.querySelector(".atlas-node[data-task-id=\"g1\"]")).toBeNull();

    fireEvent.click(categoryTrigger());
    const menu = await screen.findByRole("menu", { name: "Task category" });
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: /^All Tasks, 4 tasks?/i }));
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: "Task category" })).toBeNull();
    });

    // Both trees are on the Board and both parent edges are drawn.
    expect(document.querySelector('.atlas-node[data-task-id="g1"]')).not.toBeNull();
    expect(document.querySelector('.atlas-node[data-task-id="r1"]')).not.toBeNull();
    expect(document.querySelectorAll('.atlas-edge[data-kind="parent"]')).toHaveLength(2);
    expect(document.querySelector(".status-bar")).toHaveTextContent("4 tasks · 2 relations");
  });

  it("opens a Task from All Tasks without rewriting the category scope", async () => {
    stubCategorySnapshot([G1, GC1, R1, RC1]);
    await connectWorkspace();
    fireEvent.click(screen.getByRole("button", { name: /^all\b/i }));
    await chooseCategory("All Tasks");
    expect(categoryTrigger()).toHaveTextContent("All Tasks");
    openList();
    // Docs-scoped child: opening it must not drag the scope away from All Tasks.
    fireEvent.click(document.querySelector('.list-row[data-task-id="gc1"]') as HTMLElement);
    await waitFor(() => {
      expect(document.querySelector(".detail-pane")).not.toBeNull();
    });
    expect(categoryTrigger()).toHaveTextContent("All Tasks");
  });

  it("keeps the category across Board and List, and lets ⌘K jump across scopes", async () => {
    stubCategorySnapshot([G1, GC1, R1, RC1]);
    await connectWorkspace();
    await chooseCategory("release");

    expect(categoryTrigger()).toHaveTextContent("release");
    expect(document.querySelector('.atlas-node[data-task-id="g1"]')).toBeNull();
    expect(document.querySelector('.atlas-node[data-task-id="r1"]')).not.toBeNull();
    expect(document.querySelector(".status-bar")).toHaveTextContent("2 tasks");

    /* ⌘K searches every loaded Task; picking one outside the scope switches to
       its category so the selection is never hidden behind the scope. */
    fireEvent.keyDown(document, { key: "k", ctrlKey: true });
    const palette = await screen.findByRole("dialog", { name: /command palette/i });
    expect(within(palette).getByRole("option", { name: /release root/i })).toBeInTheDocument();
    const generalRoot = within(palette).getByRole("option", { name: /general root/i });
    fireEvent.click(generalRoot);
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: /command palette/i })).toBeNull();
      expect(categoryTrigger()).toHaveTextContent("general");
    });
    await chooseCategory("release");

    openList();
    expect(categoryTrigger()).toHaveTextContent("release");
    expect(document.querySelector('.list-row[data-task-id="r1"]')).not.toBeNull();
    expect(document.querySelector('.list-row[data-task-id="rc1"]')).not.toBeNull();
    expect(document.querySelector('.list-row[data-task-id="g1"]')).toBeNull();
    expect(document.querySelector(".list-group-head")).toBeNull();
    expect(document.querySelector(".list-group")).toBeNull();

    await openBoard();
    expect(categoryTrigger()).toHaveTextContent("release");
    expect(document.querySelector('.atlas-node[data-task-id="r1"]')).not.toBeNull();
    expect(document.querySelector('.atlas-node[data-task-id="g1"]')).toBeNull();
  });

  it("closes the Inspector and clears selection when the selected Task leaves the category", async () => {
    stubCategorySnapshot([G1, GC1, R1]);
    await connectWorkspace();
    openList();

    fireEvent.click(document.querySelector('.list-row[data-task-id="gc1"]') as HTMLElement);
    await waitFor(() => {
      expect(document.querySelector(".detail-pane")).not.toBeNull();
    });

    await chooseCategory("release");
    await waitFor(() => {
      expect(document.querySelector(".inspector-slot")).toBeNull();
      expect(document.querySelector(".detail-pane")).toBeNull();
    });
    expect(document.querySelector('.list-row[data-task-id="r1"]')).not.toBeNull();
    expect(document.querySelector('.list-row[data-task-id="gc1"]')).toBeNull();
  });

  it("keeps multi-root parent edges and auto-expands each category's roots", async () => {
    stubCategorySnapshot([G1, GC1, G2, GC2, R1, RC1]);
    await connectWorkspace();
    /* G2 is finished, so the Active default hides it; widen to All Tasks. */
    fireEvent.click(screen.getByRole("button", { name: /^all\b/i }));

    expect(document.querySelectorAll(".atlas-node")).toHaveLength(4);
    expect(document.querySelectorAll('.atlas-edge[data-kind="parent"]')).toHaveLength(2);
    openList();
    /* G2 was hidden while the scope was Active, so its branch starts collapsed;
       Expand all states the whole general tree without depending on that. */
    fireEvent.click(screen.getByRole("button", { name: /expand all task trees/i }));
    expect(document.querySelectorAll(".list-row")).toHaveLength(4);

    await openBoard();
    await chooseCategory("release");
    expect(document.querySelectorAll(".atlas-node")).toHaveLength(2);
    expect(document.querySelectorAll('.atlas-edge[data-kind="parent"]')).toHaveLength(1);
    openList();
    expect(document.querySelector('.list-row[data-task-id="rc1"]')).not.toBeNull();

    await chooseCategory("general");
    expect(document.querySelectorAll(".list-row")).toHaveLength(4);
  });

  it("opens a Worker assignment in its Root category and keeps the full report in Task Overview", async () => {
    stubColorScheme(false, true);
    // The Harness's own step title: long enough that the Worker drawer's counts
    // stay compact while Task Overview shows the full title as written.
    const text = `Building the release. ${"Build output ".repeat(100)}`.trim();
    stubCategorySnapshot(
      [
        G1,
        R1,
        {
          ...RC1,
          category: "docs",
          status: "dispatched",
          claimedWorkerId: workerRecord().workerId,
          slotId: "slot-1",
          executorKind: "claude",
          progressSummary: {
            resolvedSteps: 0,
            totalSteps: 1,
            percentage: 0,
            estimatedRemainingMs: 600_000,
          },
        },
      ],
      new Map([["rc1", [{ index: 1, title: text, status: "running" as const }]]]),
    );
    await connectWorkspace();
    expect(categoryTrigger()).toHaveTextContent("general");

    fireEvent.click(within(appBar()).getByRole("button", { name: /^Workers / }));
    const drawer = await screen.findByRole("dialog", { name: "Workers and pairing" });
    const taskButton = within(drawer).getByRole("button", { name: RC1.title });
    // The Worker slot states the derived counts, not the report's free text.
    const note = taskButton.closest("li")?.querySelector(".slot-task-note");
    expect(note).toHaveTextContent("0/1");
    expect(note).not.toHaveTextContent("Build output");
    fireEvent.click(taskButton);

    // Task detail still carries the ordered steps with the Harness's own titles.
    const report = await screen.findByLabelText("Latest Harness progress");
    expect(within(report).getByText(text)).toBeInTheDocument();
    expect(drawer).not.toBeInTheDocument();
    expect(categoryTrigger()).toHaveTextContent("release");
  });

  it("operates the shared CategoryPicker on a phone", async () => {
    stubColorScheme(false, true);
    stubCategorySnapshot([G1, GC1, R1, RC1]);
    await connectWorkspace();
    openList();

    expect(document.querySelectorAll("select")).toHaveLength(0);
    const trigger = categoryTrigger();
    expect(trigger).toHaveTextContent("CATEGORY");
    fireEvent.click(trigger);
    const menu = await screen.findByRole("menu", { name: "Task category" });
    // Names lead every row and the selected check trails the count, so the
    // menu has no left check gutter at phone width.
    const general = within(menu).getByRole("menuitemradio", { name: /general,/ });
    expect(general.firstElementChild).toHaveClass("category-picker-option-name");
    expect(general.lastElementChild).toHaveClass("category-picker-check");
    fireEvent.keyDown(general, { key: "Escape" });
    await waitFor(() => {
      expect(screen.queryByRole("menu", { name: "Task category" })).toBeNull();
    });
    expect(document.activeElement).toBe(trigger);

    await chooseCategory("release");
    expect(categoryTrigger()).toHaveTextContent("release");
    expect(document.querySelector('.list-row[data-task-id="r1"]')).not.toBeNull();
    expect(document.querySelector('.list-row[data-task-id="g1"]')).toBeNull();
  });
});
