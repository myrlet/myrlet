import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../../api/client";
import { TaskCardFactsProvider } from "../../state/TaskCardFacts";
import { buildTaskRelationIndex } from "../../model/taskRelations";
import { makeSnapshot, makeWorker, makeTaskRecord, makeDeliverable } from "../../test/fixtures";
import { StandaloneHistoryLedger } from "./StandaloneHistoryLedger";

afterEach(cleanup);

describe("StandaloneHistoryLedger", () => {
  it("starts collapsed by default and reveals finished rows and nested cancelled tombstones on expand", () => {
    const onSelect = vi.fn();
    const finished = [
      makeSnapshot("t_fin_1", { title: "Shipped release notes", status: "finished", spaceId: "myrlet" }),
    ];
    const cancelled = [
      makeSnapshot("t_can_1", {
        title: "Aborted experiment",
        status: "cancelled",
        cancelState: "uncertain",
        spaceId: "myrlet",
      }),
      makeSnapshot("t_can_2", {
        title: "Unconfirmed stop",
        status: "cancelled",
        cancelState: "failed",
        spaceId: "myrlet",
      }),
    ];

    render(
      <StandaloneHistoryLedger
        finished={finished}
        cancelled={cancelled}
        selectedTaskId={null}
        onSelectTask={onSelect}
      />,
    );

    const toggle = screen.getByRole("button", { name: /History/i });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByText("Shipped release notes")).toBeNull();

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    const drawer = document.getElementById(toggle.getAttribute("aria-controls")!);
    expect(drawer?.contains(screen.getByRole("status"))).toBe(true);
    expect(screen.getByRole("status").textContent).toContain("3 of 3");
    expect(screen.getByText("Shipped release notes")).toBeTruthy();

    // Missing steps keep their column, including for cancelled rows.
    const finishedRow = screen.getByText("Shipped release notes").closest(".history-ledger-row");
    expect(finishedRow?.children).toHaveLength(6);
    expect(finishedRow?.querySelector(".history-ledger-worker")?.textContent).toBe("—");


    // Cancelled section stays collapsed by default
    expect(screen.queryByText("Aborted experiment")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /Cancelled \(2\)/i }));
    expect(screen.getByText("Aborted experiment")).toBeTruthy();
    expect(screen.getByTitle("Cancel uncertain")).toBeTruthy();
    expect(screen.getByTitle("Cancel failed")).toBeTruthy();
    expect(screen.getByText("Unconfirmed stop")).toBeTruthy();
    expect(screen.getByText("Aborted experiment").closest("button")?.children).toHaveLength(6);

    fireEvent.click(screen.getByText("Shipped release notes"));
    expect(onSelect).toHaveBeenCalledWith("t_fin_1", ["t_fin_1", "t_can_1", "t_can_2"]);
  });
  it("searches history by the actual claimant and includes collapsed cancelled matches", () => {
    render(<StandaloneHistoryLedger open finished={[makeSnapshot("done", { title: "Other Task", status: "finished" })]}
      cancelled={[makeSnapshot("cancelled", { title: "Interrupted job", status: "cancelled", claimedWorkerId: "w" })]}
      workers={[makeWorker("w", { name: "Atlas builder" })]} selectedTaskId={null} onSelectTask={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Search history" }));
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "builder" } });
    expect(screen.getByText("Interrupted job")).toBeTruthy();
    expect(screen.getByText("Atlas builder")).toBeTruthy();
    expect(screen.queryByText("Other Task")).toBeNull();
  });
});


it("keeps abnormal termination distinct from Finished in the count and row", () => {
  render(<StandaloneHistoryLedger open finished={[makeSnapshot("error", { status: "failed" }),
    makeSnapshot("done", { status: "finished" })]} cancelled={[]} selectedTaskId={null} onSelectTask={vi.fn()} />);
  expect(screen.getByText("1 finished · 1 failed")).toBeTruthy();
  expect(screen.getByText("Task error").closest("button")?.querySelector('svg[data-status="failed"]')).toBeTruthy();
});

it("reads an archived result on expansion only and keeps opening the task separate", async () => {
  const tasks = ["a", "b"].map(id => makeSnapshot(id, { status: "finished", archivedAtMs: 5, activityCount: 7 }));
  const getTask = vi.fn(async (id: string) => ({ task: makeTaskRecord(id, { status: "finished", archivedAtMs: 5,
    deliverable: makeDeliverable({ result: id === "a" ? { markdown: "**Ready for review**", sha256: "digest", recordedAtMs: 1 } : null }) }) }));
  const onSelect = vi.fn();
  render(<TaskCardFactsProvider graph={buildTaskRelationIndex(tasks)} tasks={tasks} workers={[]} selected={null}
    client={{ getTask } as unknown as HubClient}>
    <StandaloneHistoryLedger open finished={tasks} cancelled={[]} selectedTaskId={null} onSelectTask={onSelect} />
  </TaskCardFactsProvider>);
  expect(getTask).not.toHaveBeenCalled();
  const preview = screen.getByRole("button", { name: "Result preview for Task a" });
  fireEvent.click(preview);
  expect(await screen.findByText("Ready for review")).toBeTruthy();
  expect(screen.getByText(/7 events/)).toBeTruthy();
  expect(getTask).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByRole("button", { name: "Result preview for Task b" }));
  expect(await screen.findByText("No task result reported.")).toBeTruthy();
  expect(screen.queryByText("Ready for review")).toBeNull();
  expect(preview.getAttribute("aria-expanded")).toBe("false");
  expect(onSelect).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("Task b"));
  expect(onSelect).toHaveBeenCalledWith("b", ["a", "b"]);
});

it("resizes by keyboard, restores the chosen height and returns Escape to the dock toggle", () => {
  render(<StandaloneHistoryLedger finished={[makeSnapshot("done", { status: "finished" })]}
    cancelled={[]} selectedTaskId={null} onSelectTask={vi.fn()} />);
  const handle = screen.getByRole("separator", { name: "Resize History" });
  const toggle = screen.getByRole("button", { name: /^History/ });
  const height = () => Number(handle.getAttribute("aria-valuenow"));
  fireEvent.keyDown(handle, { key: "End" });
  expect(height()).toBe(Number(handle.getAttribute("aria-valuemax")));
  const max = height();
  fireEvent.keyDown(handle, { key: "ArrowDown" });
  expect(height()).toBe(max - 36);
  fireEvent.keyDown(handle, { key: "Home" });
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  fireEvent.keyDown(handle, { key: "Enter" });
  expect(height()).toBe(max - 36);
  fireEvent.keyDown(handle, { key: "Escape" });
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  expect(document.activeElement).toBe(toggle);
});

it("snaps a short drag back to the collapsed dock and measures longer drags from its outer height", () => {
  render(<StandaloneHistoryLedger finished={[makeSnapshot("done", { status: "finished" })]}
    cancelled={[]} selectedTaskId={null} onSelectTask={vi.fn()} />);
  const handle = screen.getByRole("separator", { name: "Resize History" });
  handle.setPointerCapture = vi.fn();
  handle.parentElement!.getBoundingClientRect = () => new DOMRect(0, 0, 390, 48);
  function drag(distance: number) {
    fireEvent(handle, new MouseEvent("pointerdown", { bubbles: true, clientY: 400 }));
    fireEvent(handle, new MouseEvent("pointerup", { bubbles: true, clientY: 400 - distance }));
  }
  drag(4);
  expect(handle.getAttribute("aria-valuetext")).toBe("Collapsed");
  drag(210);
  expect(handle.getAttribute("aria-valuenow")).toBe("258");
});
