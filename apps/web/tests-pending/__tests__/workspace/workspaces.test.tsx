/**
 * Workspace scope across Board, List, status counts, and the shared picker.
 *
 * Each Task belongs to its own Workspace; a child may differ from its parent.
 * The catalog includes Workspaces that currently hold no loaded Task.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { SnapshotTaskSummary, Workspace } from "../../api/types";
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

function workspace(id: string, name: string): Workspace {
  return { id, name, prompt: null, createdAtMs: 1, updatedAtMs: 1 };
}

const WORKSPACES = [
  workspace("general", "General"),
  workspace("docs", "Docs"),
  workspace("release", "Release"),
  workspace("empty", "Empty"),
];

function stubWorkspaceSnapshot(
  tasks: readonly SnapshotTaskSummary[],
  stepsByTask: ReadonlyMap<string, ReturnType<typeof progressSteps>> = new Map(),
): void {
  const byId = new Map(tasks.map((task) => [task.id, task]));
  stubFetch((url) => {
    const path = url.replace(/^https?:\/\/[^/]+/, "");
    if (path.startsWith("/v1/events")) {
      return idleEventStream();
    }
    if (path.startsWith("/v1/workspaces")) {
      return jsonResponse({ workspaces: WORKSPACES });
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

function workspaceTrigger(): HTMLElement {
  return within(screen.getByRole("toolbar", { name: /filters and view controls/i })).getByRole(
    "button",
    { name: /workspace:/i },
  );
}

async function chooseWorkspace(name: string): Promise<void> {
  fireEvent.click(workspaceTrigger());
  const menu = await screen.findByRole("menu", { name: "Workspace" });
  fireEvent.click(within(menu).getByRole("menuitemradio", { name: new RegExp(`^${name},`) }));
  await waitFor(() => {
    expect(screen.queryByRole("menu", { name: "Workspace" })).toBeNull();
  });
}

const PARENT = summary({
  id: "parent",
  title: "General parent",
  status: "dispatched",
  workspaceId: "general",
});
const CHILD = summary({
  id: "child",
  title: "Docs child",
  parentTaskId: "parent",
  rootTaskId: "parent",
  depth: 2,
  status: "held",
  workspaceId: "docs",
});
const RELEASE = summary({
  id: "release",
  title: "Release root",
  status: "queued",
  workspaceId: "release",
});

beforeEach(installWorkspaceHub);
afterEach(resetWorkspaceTest);

describe("Workspace scope", () => {
  it("defaults to All Tasks and scopes a mismatched parent and child by their own ids", async () => {
    stubWorkspaceSnapshot([PARENT, CHILD, RELEASE]);
    await connectWorkspace();
    await openBoard();

    expect(workspaceTrigger()).toHaveTextContent("All Tasks");
    expect(document.querySelector('.atlas-node[data-task-id="parent"]')).not.toBeNull();
    expect(document.querySelector('.atlas-node[data-task-id="child"]')).not.toBeNull();

    await chooseWorkspace("Docs");
    expect(workspaceTrigger()).toHaveTextContent("Docs");
    expect(document.querySelector('.atlas-node[data-task-id="child"]')).not.toBeNull();
    expect(document.querySelector('.atlas-node[data-task-id="parent"]')).toBeNull();

    await chooseWorkspace("General");
    expect(document.querySelector('.atlas-node[data-task-id="parent"]')).not.toBeNull();
    expect(document.querySelector('.atlas-node[data-task-id="child"]')).toBeNull();

    // An empty catalog Workspace is selectable and truthfully shows no Task.
    await chooseWorkspace("Empty");
    expect(document.querySelectorAll(".atlas-node")).toHaveLength(0);
  });

  it("counts only the Tasks in the selected Workspace", async () => {
    stubWorkspaceSnapshot([PARENT, CHILD, RELEASE]);
    await connectWorkspace();
    await chooseWorkspace("Docs");

    const statusBar = document.querySelector(".status-bar") as HTMLElement;
    expect(statusBar).toHaveTextContent("1");
    expect(statusBar).not.toHaveTextContent("3 tasks");
  });

  it("keeps the All Tasks scope open while inspecting a Task from another Workspace", async () => {
    stubWorkspaceSnapshot([PARENT, CHILD, RELEASE]);
    await connectWorkspace();
    openList();
    fireEvent.click(document.querySelector('.list-row[data-task-id="child"]') as HTMLElement);
    await waitFor(() => {
      expect(document.querySelector(".detail-pane")).not.toBeNull();
    });
    expect(workspaceTrigger()).toHaveTextContent("All Tasks");
  });

  it("jumps to a Task in another Workspace from the command palette and switches scope", async () => {
    stubWorkspaceSnapshot([PARENT, CHILD, RELEASE]);
    await connectWorkspace();
    await openBoard();
    await chooseWorkspace("General");

    openList();
    fireEvent.keyDown(document, { key: "k", ctrlKey: true });
    const palette = await screen.findByRole("dialog", { name: /command palette/i });
    fireEvent.change(within(palette).getByRole("textbox"), {
      target: { value: "docs child" },
    });
    fireEvent.click(within(palette).getByRole("option", { name: /docs child/i }));

    await waitFor(() => {
      expect(workspaceTrigger()).toHaveTextContent("Docs");
    });
    expect(document.querySelector('.list-row[data-task-id="child"]')).not.toBeNull();
  });
});
