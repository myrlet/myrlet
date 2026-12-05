/**
 * The Report pane reads Results only.
 *
 * A live Task whose `harnessSummary` changed but whose `resultMarkdown` is null
 * must not have that Summary rendered through the Result reader.
 */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeTaskRecord } from "../../test/fixtures";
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
  it("never substitutes a live Harness Summary for a missing Result", async () => {
    const live = makeTaskRecord("task-1", {
      resultMarkdown: null,
      harnessSummary: "Interim assistant message",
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
    expect(screen.getByText("复制结果")).toBeTruthy();
    expect(screen.getByText(/结果记录于/)).toBeTruthy();
  });

  it("uses a live Result when the Hub updates it", async () => {
    const live = makeTaskRecord("task-1", {
      resultMarkdown: "# Updated result",
      harnessSummary: "Interim assistant message",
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
