/**
 * UI-01: the ⌘K palette searches every loaded Task, not only the first 30.
 *
 * The Task list is bounded only after matching, so a Task past the first page
 * of the Snapshot is still reachable by title, id, or Workspace.
 */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { CommandPalette } from "./CommandPalette";
import type { SnapshotTaskSummary } from "../api/types";
import { makeSnapshot } from "../test/fixtures";

afterEach(cleanup);

const NOOP = (): void => undefined;

function renderPalette(tasks: readonly SnapshotTaskSummary[]) {
  render(
    <CommandPalette
      open
      mode="list"
      tasks={tasks}
      selectedTask={null}
      theme="system"
      onClose={NOOP}
      onSelectTask={NOOP}
      onSelectMode={NOOP}
      onOpenWorkers={NOOP}
      onToggleInspector={NOOP}
      onFitBoard={NOOP}
      onArrangeBoard={NOOP}
      onChangeTheme={vi.fn()}
    />,
  );
}

describe("CommandPalette Task search", () => {
  it("finds a Task that sits after the first 30 entries", () => {
    const tasks = Array.from({ length: 40 }, (_value, index) =>
      makeSnapshot(`task-${String(index + 1).padStart(3, "0")}`, {
        title: index === 39 ? "Needle beyond thirty" : `Routine task ${index + 1}`,
      }),
    );
    renderPalette(tasks);

    fireEvent.change(
      screen.getByLabelText("Search commands, Tasks, views, and appearance"),
      { target: { value: "needle" } },
    );

    expect(screen.getByText("Needle beyond thirty")).toBeTruthy();
  });

  it("still bounds the Task group to 30 rows", () => {
    const tasks = Array.from({ length: 40 }, (_value, index) =>
      makeSnapshot(`task-${String(index + 1).padStart(3, "0")}`, {
        title: `Routine task ${index + 1}`,
      }),
    );
    const { container } = render(
      <CommandPalette
        open
        mode="list"
        tasks={tasks}
        selectedTask={null}
        theme="system"
        onClose={NOOP}
        onSelectTask={NOOP}
        onSelectMode={NOOP}
        onOpenWorkers={NOOP}
        onToggleInspector={NOOP}
        onFitBoard={NOOP}
        onArrangeBoard={NOOP}
        onChangeTheme={NOOP}
      />,
    );

    const taskGroup = container.querySelectorAll(".palette-group")[0];
    expect(taskGroup?.querySelectorAll('[role="option"]')).toHaveLength(30);
  });
});
