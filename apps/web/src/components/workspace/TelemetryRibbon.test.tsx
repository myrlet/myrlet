import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { emptyRoundStats, makeSnapshot, makeWorker } from "../../test/fixtures";
import { slotMix } from "../../model/dispatch";
import { scopeTelemetry, TelemetryRibbon } from "./TelemetryRibbon";

afterEach(cleanup);

it("shows global capacity and scoped completion only when statistics are open", () => {
  const tasks = [makeSnapshot("done", { status: "finished" }), makeSnapshot("cancel", { status: "cancelled" })];
  const mix = slotMix([makeWorker("w", { online: true, activeTasks: 0, inventory: { slots: 8, capabilities: [], executors: [] } })], tasks);
  const view = render(<TelemetryRibbon tasks={tasks} mix={mix} scope="Work" stale={false} />);
  expect(view.queryByRole("dialog")).toBeNull();
  fireEvent.click(view.getByRole("button", { name: /Workspace statistics · 0\/8 slots/ }));
  const dialog = view.getByRole("dialog", { name: "Workspace statistics" });
  const panel = within(dialog);
  expect(panel.getByRole("heading", { name: "All schedulable Workers" })).toBeTruthy();
  expect(panel.getByRole("heading", { name: "Work" })).toBeTruthy();
  expect(panel.getByText("1/2")).toBeTruthy();
  expect(dialog.querySelector(".telemetry-ring")?.textContent).toBe("");
  expect(dialog.querySelectorAll(".telemetry-slot-grid i")).toHaveLength(8);
  expect(panel.queryByText(/Last reported/i)).toBeNull();
});

it("labels stale readings and does not invent zero capacity or cache usage", () => {
  const view = render(<TelemetryRibbon tasks={[]} mix={slotMix([], [])} scope="All Tasks" stale />);
  fireEvent.click(view.getByRole("button", { name: /Last reported/ }));
  const panel = within(view.getByRole("dialog"));
  expect(panel.getByText("Showing last reported data")).toBeTruthy();
  expect(panel.getByText("Slot capacity unavailable")).toBeTruthy();
  expect(panel.queryByText(/0%/)).toBeNull();
  expect(panel.queryByRole("img")).toBeNull();
});

it("does not floor time percentages or infer cache hits from missing counters", () => {
  expect(scopeTelemetry([], 100)).toMatchObject({ active: null, cache: null });
  const task = makeSnapshot("known", { createdAtMs: 0, rounds: emptyRoundStats({ activeMs: 1 }) });
  expect(scopeTelemetry([task], 100)).toMatchObject({ active: .01, cache: null });
});
