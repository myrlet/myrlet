/**
 * Result vs Summary semantics on the Task surface.
 *
 * `harnessSummary` is the Harness's last assistant text, explicitly not a
 * Result. The Result reader and its "view result" trigger must be driven only
 * by `resultMarkdown`; a Summary never masquerades as one.
 */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeTaskRecord } from "../../test/fixtures";
import { TaskDeliverables } from "./TaskDeliverables";

afterEach(cleanup);

function renderDeliverables(task: ReturnType<typeof makeTaskRecord>) {
  return render(
    <TaskDeliverables task={task} outputs={[]} loaded onOpenReport={vi.fn()} />,
  );
}

describe("TaskDeliverables Result presence", () => {
  it("offers the reader for a Result-only Task", () => {
    renderDeliverables(makeTaskRecord("result-only", { resultMarkdown: "# Result" }));
    expect(screen.getByRole("button", { name: "查看结果" })).toBeTruthy();
    expect(screen.queryByText("暂无交付物。")).toBeNull();
  });

  it("does not treat a Summary-only Task as having a Result", () => {
    renderDeliverables(
      makeTaskRecord("summary-only", { harnessSummary: "Interim assistant message" }),
    );
    expect(screen.queryByRole("button", { name: "查看结果" })).toBeNull();
    expect(screen.getByText("暂无交付物。")).toBeTruthy();
  });

  it("offers the reader when both are present, without confusing the sources", () => {
    renderDeliverables(
      makeTaskRecord("both", {
        resultMarkdown: "# Result",
        harnessSummary: "Interim assistant message",
      }),
    );
    expect(screen.getByRole("button", { name: "查看结果" })).toBeTruthy();
  });

  it("states the empty case when neither is present", () => {
    renderDeliverables(makeTaskRecord("neither"));
    expect(screen.queryByRole("button", { name: "查看结果" })).toBeNull();
    expect(screen.getByText("暂无交付物。")).toBeTruthy();
  });
});
