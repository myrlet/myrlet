/**
 * Progress projections: the Harness's own step statuses and counts are shown
 * exactly as reported. Progress carries no whole-Task estimate or countdown.
 */

import "@testing-library/jest-dom/vitest";

import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { OutlineRow } from "../../components/taskTree/OutlineRow";
import type { OutlineRowProps } from "../../components/taskTree/OutlineRow";
import { formatProgressCounts } from "../../format";
import { buildTaskTreeRows } from "../../model/taskTree";
import { progressSummary, taskSummary, workerRecord } from "../support/fixtures";

const workerById = new Map([[workerRecord().workerId, workerRecord()]]);

function rowProps(taskId: string): OutlineRowProps {
  const row = buildTaskTreeRows(
    [
      taskSummary({
        id: taskId,
        title: "Publish",
        status: "dispatched",
        claimedWorkerId: "wkr_00000000000a",
        slotId: "slot-1",
        executorKind: "claude",
        progressSummary: progressSummary(),
      }),
    ],
    new Set(),
  )[0];
  return {
    row,
    selected: false,
    workerById,
    onSelectTask: () => undefined,
    onToggleExpand: () => undefined,
    onCopyId: () => undefined,
    compact: false,
  };
}

afterEach(cleanup);

describe("Progress formatting", () => {
  it("renders resolved counts and a null percentage as reported", () => {
    expect(formatProgressCounts(progressSummary())).toBe("1/3");
    // An accepted empty plan is zero of zero, never hidden behind a percentage.
    expect(
      formatProgressCounts(progressSummary({ resolvedSteps: 0, totalSteps: 0, percentage: null })),
    ).toBe("0/0");
    // No report at all is unknown, not zero.
    expect(formatProgressCounts(null)).toBe("—");
  });

  it("keeps an empty plan visible with zero counts and no percentage", () => {
    const props = rowProps("t4");
    const row = {
      ...props.row,
      task: {
        ...props.row.task,
        progressSummary: progressSummary({
          resolvedSteps: 0,
          totalSteps: 0,
          percentage: null,
        }),
      },
    };
    render(<OutlineRow {...props} row={row} />);

    const cell = document.querySelector(".list-cell-progress") as HTMLElement;
    expect(cell).toHaveAttribute("data-progress", "reported");
    expect(within(cell).getByText(/0\/0/)).toBeInTheDocument();
    expect(within(cell).queryByText(/%/)).toBeNull();
  });

  it("states no Progress for a claimed Task that never reported", () => {
    const props = rowProps("t4");
    render(
      <OutlineRow
        {...props}
        row={{ ...props.row, task: { ...props.row.task, progressSummary: null } }}
      />,
    );

    const cell = document.querySelector(".list-cell-progress") as HTMLElement;
    expect(cell).toHaveAttribute("data-progress", "none");
    expect(screen.getByText("No progress")).toBeInTheDocument();
  });
});
