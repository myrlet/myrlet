import { fireEvent, render } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { makeDeliverable, makeTaskRecord } from "../../test/fixtures";
import { RoundComparison } from "./RoundComparison";

it("opens comparable rounds once and preserves a manual collapse on refresh", () => {
  const task = makeTaskRecord("compare");
  const rounds = [1, 2].map(number => ({ taskId: task.id, number, startedAtMs: 100, endedAtMs: number * 100,
    usage: null, reason: null, requestId: null, completedSteps: 0, knownSteps: 0, hasResult: false }));
  const view = render(<RoundComparison rounds={rounds} task={task} open={vi.fn()} autoExpand />);
  const panel = view.container.querySelector("details")!;
  expect(panel.open).toBe(true);
  expect(panel.querySelector('[title="Time: 100ms"] i')).toBeTruthy();
  fireEvent.click(view.getByText("Compare rounds"));
  fireEvent(panel, new Event("toggle"));
  view.rerender(<RoundComparison rounds={[...rounds]} task={{ ...task }} open={vi.fn()} autoExpand />);
  expect(panel.open).toBe(false);
});

it("compares only reported metrics and attributes files to their source round", () => {
  const file = { name: "log", id: "a", sizeBytes: 3, mediaType: null, sha256: "abc" };
  const task = makeTaskRecord("task", { deliverable: makeDeliverable({ artifacts: [file, { ...file, id: "b", sourceRoundNumber: 2 }] }) });
  const row = { taskId: task.id, number: 1, startedAtMs: 500, endedAtMs: null, usage: null, reason: null,
    requestId: null, completedSteps: 0, knownSteps: 0, hasResult: false };
  const open = vi.fn();
  const view = render(<RoundComparison rounds={[row, { ...row, number: 2, endedAtMs: 700, toolCallCount: 0 }]} task={task} open={open} autoExpand />);
  expect(view.container.querySelector("details")?.open).toBe(false);
  const buttons = view.container.querySelectorAll("button");
  expect(buttons[0].textContent).toBe("R1————");
  expect(buttons[1].textContent).toBe("R2200ms—01");
  expect(buttons[1].querySelector('[title="Time: 200ms"] i')).toBeNull();
  fireEvent.click(buttons[1]);
  expect(open).toHaveBeenCalledWith(2);
});
