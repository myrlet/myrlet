import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { emptyRoundStats, makeSnapshot, makeWorker } from "../../test/fixtures";
import { slotMix } from "../../model/dispatch";
import { scopeTelemetry, TelemetryRibbon } from "./TelemetryRibbon";

afterEach(cleanup);

it("separates the completion count from the arc and keeps all slots in one ribbon", () => {
  const tasks = [makeSnapshot("done", { status: "finished" }), makeSnapshot("cancel", { status: "cancelled" })];
  const mix = slotMix([makeWorker("w", { online: true, activeTasks: 0, inventory: { slots: 8, capabilities: [], executors: [] } })], tasks);
  const view = render(<TelemetryRibbon tasks={tasks} mix={mix} />);
  expect(view.getByText("1/2 done")).toBeTruthy();
  expect(view.container.querySelector(".telemetry-ring")?.textContent).toBe("");
  expect(view.container.querySelectorAll(".telemetry-slot-grid i")).toHaveLength(8);
});

it("does not floor time percentages or infer cache hits from missing counters", () => {
  expect(scopeTelemetry([], 100)).toMatchObject({ active: null, cache: null });
  const task = makeSnapshot("known", { createdAtMs: 0, rounds: emptyRoundStats({ activeMs: 1 }) });
  expect(scopeTelemetry([task], 100)).toMatchObject({ active: .01, cache: null });
});
