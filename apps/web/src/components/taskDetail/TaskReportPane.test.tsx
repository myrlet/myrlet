/**
 * The Report pane reads Results only.
 *
 * A live Task whose Deliverable Summary changed but whose Result is null must
 * not have that Summary rendered through the Result reader.
 */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeDeliverable, makeTaskRecord } from "../../test/fixtures";
import { TaskReportPane } from "../TaskReportPane";

afterEach(cleanup);

const REPORT = {
  taskId: "task-1",
  title: "Task",
  markdown: "# Recorded result",
  recordedAtMs: 1,
  scrollTop: 0,
};

describe("TaskReportPane source semantics", () => {
  it("never substitutes a live Deliverable Summary for a missing Result", async () => {
    const live = makeTaskRecord("task-1", {
      deliverable: makeDeliverable({ summary: "Interim assistant message" }),
    });
    render(
      <TaskReportPane
        report={REPORT}
        onClose={vi.fn()}
        onCopyText={vi.fn()}
        liveTask={live}
      />,
    );

    expect(await screen.findByText(/Recorded result/)).toBeTruthy();
    expect(screen.queryByText("Interim assistant message")).toBeNull();
    expect(screen.getByText("Copy result")).toBeTruthy();
    expect(screen.getByText(/Result recorded/)).toBeTruthy();
  });

  it("uses a live Result when the Hub updates it", async () => {
    const live = makeTaskRecord("task-1", {
      deliverable: makeDeliverable({
        summary: "Interim assistant message",
        result: { markdown: "# Updated result", sha256: "a".repeat(64), recordedAtMs: 2 },
      }),
    });
    render(
      <TaskReportPane
        report={REPORT}
        onClose={vi.fn()}
        onCopyText={vi.fn()}
        liveTask={live}
      />,
    );

    expect(await screen.findByText(/Updated result/)).toBeTruthy();
    expect(screen.queryByText(/Recorded result/)).toBeNull();
  });
});
