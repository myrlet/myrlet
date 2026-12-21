import { concurrency, runningAt } from "../../model/concurrency";
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { makeSnapshot, makeWorker } from "../../test/fixtures";
import { SlotTimeline } from "./SlotTimeline";

const tasks = [["z", 10], ["a", 1], ["z", 2], ["z", 1], ["a", 2]] as const;
const claims = tasks.map(([worker, slot]) => makeSnapshot(`${worker}-${slot}`, {
  claimedWorkerId: worker, slotId: `slot-${slot}`,
}));
vi.mock("../../state/TaskCardFacts", () => ({
  useTaskCardFacts: () => ({ factsById: new Map(), workerById: new Map([
    ["a", makeWorker("a", { name: "mac-mini" })], ["z", makeWorker("z", { name: "dev" })],
  ]) }),
}));
vi.mock("../../state/TaskClockContext", () => ({ useTaskClock: () => 100 }));
vi.mock("../../state/DispatchContext", () => ({
  useDispatchFacts: () => ({ hours: 2, byId: new Map(), observations: new Map(claims.map(({ id }) =>
    [id, { rounds: [{ number: 1, startedAtMs: 1, endedAtMs: 80 }] }])) }),
}));

afterEach(cleanup);

it("orders lanes by displayed Worker and numeric Slot independent of snapshot arrival", () => {
  const view = render(<SlotTimeline tasks={claims} />);
  const labels = () => Array.from(view.container.querySelectorAll(".timeline-lane > span"), n => n.textContent);
  const expected = ["dev · S1", "dev · S2", "dev · S10", "mac-mini · S1", "mac-mini · S2"];
  expect(labels()).toEqual(expected);
  view.rerender(<SlotTimeline tasks={[...claims].reverse()} />);
  expect(labels()).toEqual(expected);
});

it("clips concurrency and combines simultaneous handoffs without counting idle or failed markers", () => {
  const rows = [
    { start: 0, end: 30, state: "Running" }, { start: 20, end: 45, state: "Running" },
    { start: 30, end: 50, state: "Running" }, { start: 30, end: 50, state: "Idle" },
    { start: 0, end: 30, state: "Failed" },
  ];
  expect(concurrency(rows, 10, 50)).toEqual({ peak: 2, points: [
    { time: 10, running: 1 }, { time: 20, running: 2 }, { time: 30, running: 2 }, { time: 45, running: 1 },
  ] });
});

it("reads running slots at a pointer time, including boundaries", () => {
  const { points } = concurrency([{ start: 10, end: 25, state: "Running" }, { start: 20, end: 32, state: "Running" }], 0, 50);
  expect([5, 10, 20, 25, 32].map(t => runningAt(points, t))).toEqual([0, 1, 2, 1, 0]);
});
