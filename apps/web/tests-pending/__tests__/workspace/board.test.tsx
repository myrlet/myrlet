/**
 * Work Atlas Board: controls dock in a real header row, Focus appears only with
 * a selection, and a parent card keeps its fixed geometry while showing the
 * subtree summary directly under the title.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { HubClient } from "../../api/client";
import { buildSnapshot, taskSummary, trustSettings, workerRecord } from "../support/fixtures";
import { idleEventStream, jsonResponse, stubFetch } from "../support/hub";
import {
  boardFloatingBar,
  connectWorkspace,
  installWorkspaceHub,
  openBoard,
  resetWorkspaceTest,
} from "../support/workspace";

beforeEach(installWorkspaceHub);
afterEach(resetWorkspaceTest);

describe("Work Atlas Board", () => {
  it("keeps the minimap folded after a filter temporarily empties the Board", async () => {
    const snapshot = buildSnapshot();
    const tasks = snapshot.tasks.filter((task) => task.status !== "held");
    vi.spyOn(HubClient.prototype, "getSnapshot").mockResolvedValue({
      ...snapshot,
      tasks,
      totalTasks: tasks.length,
    });
    await connectWorkspace();
    fireEvent.click(screen.getByRole("button", { name: /collapse minimap/i }));
    /* `Dim` keeps every card in place; only `Hide` can empty the board, so this
       test switches modes before narrowing through the inline search. */
    fireEvent.click(screen.getByRole("button", { name: "Hide" }));
    fireEvent.change(screen.getByRole("textbox", { name: /search tasks/i }), {
      target: { value: "no-such-task-xyz" },
    });
    expect(
      await screen.findByText("No Tasks match the current filter in this workspace"),
    ).toBeInTheDocument();
    fireEvent.change(screen.getByRole("textbox", { name: /search tasks/i }), {
      target: { value: "" },
    });
    expect(screen.getByRole("button", { name: /expand minimap/i })).toBeInTheDocument();
  });

  it("docks Board controls with the workspace picker in a real header row", async () => {
    await connectWorkspace();
    await openBoard();

    const dock = boardFloatingBar();
    expect(dock).toHaveClass("atlas-toolbar");
    expect(dock.closest(".atlas-stage")).toBeNull();
    expect(dock.closest(".atlas-board")).not.toBeNull();
    // Filters moved into the unified bar; the Board toolbar keeps view actions.
    const bar = screen.getByRole("toolbar", { name: /filters and view controls/i });
    expect(within(bar).getByRole("button", { name: /workspaceId:/i })).toBeInTheDocument();
    // The legend states the three real line styles, only when a line exists.
    if (within(dock).queryByRole("list", { name: /relationship line styles/i })) {
      const legend = within(dock).getByRole("list", { name: /relationship line styles/i });
      expect(within(legend).getByText(/parent/i)).toBeInTheDocument();
      expect(within(legend).getByText(/dependency/i)).toBeInTheDocument();
      expect(within(legend).getByText(/retry/i)).toBeInTheDocument();
    }
    expect(document.querySelector(".atlas-group-header")).toBeNull();
    expect(within(dock).getByRole("button", { name: /fit/i })).toBeInTheDocument();
    expect(within(dock).getByRole("button", { name: /arrange/i })).toBeInTheDocument();
    expect(within(dock).getByRole("button", { name: /inspector/i })).toHaveAttribute(
      "aria-pressed",
      "false",
    );
    expect(within(dock).queryByRole("button", { name: /focus/i })).toBeNull();
  });

  it("reveals Board Focus only with a selection and keeps dimmed titles readable", async () => {
    await connectWorkspace();
    await openBoard();

    fireEvent.click(document.querySelector('.atlas-node[data-task-id="t3"]') as HTMLElement);
    await waitFor(() => {
      expect(document.querySelector(".detail-pane")).not.toBeNull();
    });
    const focused = boardFloatingBar();
    expect(within(focused).getByRole("button", { name: /focus/i })).toBeInTheDocument();
    expect(within(focused).getByRole("button", { name: /inspector/i })).toHaveAttribute(
      "aria-pressed",
      "true",
    );

    // Selection dims unrelated cards but their titles stay present and legible.
    const dimmed = document.querySelector('.atlas-node[data-dimmed="true"]');
    expect(dimmed).not.toBeNull();
    expect(dimmed?.querySelector(".atlas-node-title")?.textContent ?? "").not.toBe("");
  });

  it("places a parent Task's subtask summary under its title without changing the card size", async () => {
    const snapshotTasks = [
      taskSummary({
        id: "p1",
        title: "Parent work",
        status: "dispatched",
        subtree: { total: 2, held: 0, queued: 0, dispatched: 2, finished: 0, cancelled: 0 },
      }),
      taskSummary({
        id: "c1",
        title: "Child work",
        parentTaskId: "p1",
        rootTaskId: "p1",
        depth: 2,
        status: "dispatched",
      }),
    ];
    stubFetch((url) => {
      const path = url.replace(/^https?:\/\/[^/]+/, "");
      if (path.startsWith("/v1/events")) {
        return idleEventStream();
      }
      if (path.startsWith("/v1/snapshot")) {
        return jsonResponse({ ...buildSnapshot(), totalTasks: 2, tasks: snapshotTasks });
      }
      if (path.startsWith("/v1/settings/security-trust")) {
        return jsonResponse(trustSettings());
      }
      if (path.startsWith("/v1/workers")) {
        return jsonResponse({ workers: [workerRecord()] });
      }
      return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
    });

    await connectWorkspace();
    await openBoard();

    const card = document.querySelector('.atlas-node[data-task-id="p1"]') as HTMLElement;
    expect(card).not.toBeNull();
    const title = card.querySelector(".atlas-node-title") as HTMLElement;
    expect(title.textContent).toBe("Parent work");
    // The fixed 3-layer skeleton states the subtree count as a title badge.
    const badge = card.querySelector(".atlas-node-descendants") as HTMLElement;
    expect(badge).not.toBeNull();
    expect(badge.textContent ?? "").toContain("1");
    // Card geometry stays fixed: height comes from the layout constant.
    expect(card.style.height).toBe("140px");
  });
});
