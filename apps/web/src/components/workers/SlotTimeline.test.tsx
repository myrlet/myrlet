import { concurrency, runningAt } from "../../model/concurrency";
import { useState } from "react";
import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { emptyRoundStats, makeSnapshot, makeWorker } from "../../test/fixtures";
import type { RoundSummary, SnapshotTaskSummary } from "../../api/types";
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
type SampleRound = Pick<RoundSummary, "number" | "startedAtMs" | "endedAtMs"> & Partial<Pick<RoundSummary, "reason">>;
function timeline(tasks: SnapshotTaskSummary[]) {
  const groups = ["z", "a"].map(id => ({ worker: makeWorker(id, { name: id === "a" ? "mac-mini" : "dev" }),
    claims: tasks.filter(task => task.claimedWorkerId === id) }));
  return <SlotTimeline tasks={tasks} groups={groups} />;
}
const sample = { clock: 100, connected: true };
vi.mock("../../state/TaskClockContext", () => ({ useTaskClock: () => sample.clock }));
vi.mock("../../state/DispatchContext", () => {
  const useDispatchFacts = () => {
    const [timelineWindow, setTimelineWindow] = useState("auto");
    return { connected: sample.connected, timelineWindow, setTimelineWindow, byId: new Map(),
      observations: new Map<string, { rounds: readonly SampleRound[] }>([
        ...claims.map(({ id }) => [id, { rounds: [{ number: 1, startedAtMs: 1, endedAtMs: 80 }] }] as const),
        ["earlier", { rounds: [{ number: 1, startedAtMs: 1, endedAtMs: 30 }] }],
        ["blink", { rounds: [{ number: 1, startedAtMs: 60, endedAtMs: 97 }] }],
        ["interrupted", { rounds: [{ number: 1, startedAtMs: 1, endedAtMs: 30, reason: "interrupted" }] }],
        ["live", { rounds: [{ number: 1, startedAtMs: 3000000, endedAtMs: null }] }],
        ["past-long", { rounds: [{ number: 1, startedAtMs: 1000000, endedAtMs: 2200000 }] }],
        ["offline-old", { rounds: [{ number: 1, startedAtMs: 1000000, endedAtMs: null }] }],
        ["idle", { rounds: [{ number: 1, startedAtMs: 100, endedAtMs: 200, reason: "idle" }] }],
      ]),
    };
  };
  return {
    useDispatchFacts,
    useDispatchSelector: (selector: (state: ReturnType<typeof useDispatchFacts>) => unknown) => selector(useDispatchFacts()),
  };
});

afterEach(() => { cleanup(); sample.clock = 100; sample.connected = true; });

it("fits the current round independently of old idle slots and honors a fixed window", () => {
  sample.clock = 3600000;
  const live = makeSnapshot("live", { status: "running", workerOnline: true, claimedWorkerId: "a", slotId: "slot-1",
    rounds: emptyRoundStats({ observed: 1, current: 1 }) });
  const idle = makeSnapshot("idle", { status: "idle", workerOnline: true, claimedWorkerId: "a", slotId: "slot-2",
    rounds: emptyRoundStats({ observed: 1 }) });
  const view = render(timeline([live, idle]));
  const bar = () => view.container.querySelector<HTMLElement>('[data-state="Running"]')!;
  expect(bar().style.left).toBe("20%");
  expect(bar().style.width).toBe("80%");
  expect(view.container.querySelector<HTMLElement>('[data-state="Idle"]')?.style.width).toBe("100%");
  expect(view.getByText(/^Now /)).toBeTruthy();
  fireEvent.click(view.getByText("2h"));
  expect(parseFloat(bar().style.width)).toBeCloseTo(8.33, 1);
  expect(view.getByText(/^Through now · .+ → /)).toBeTruthy();
});

it.each([[false, true], [true, false]])("does not time an open round with Worker online %s and Hub connected %s", (workerOnline, connected) => {
  sample.clock = 3600000;
  sample.connected = connected;
  const task = makeSnapshot("live", { status: "running", workerOnline, claimedWorkerId: "a", slotId: "slot-1",
    rounds: emptyRoundStats({ observed: 1, current: 1 }) });
  const view = render(timeline([task]));
  expect(view.getByRole("button", { name: /Last observed Running.*End unknown/ })).toBeTruthy();
  expect(view.container.querySelector('button[data-state="Running"], .timeline-wave')).toBeNull();
  const axis = view.container.querySelector(".timeline-axis")!;
  const labels = axis.textContent;
  sample.clock += 60000;
  view.rerender(timeline([task]));
  expect(axis.textContent).toBe(labels);
  expect(axis.textContent).not.toContain("now");
});

it("orders lanes by displayed Worker and numeric Slot independent of snapshot arrival", () => {
  const view = render(timeline(claims));
  const labels = () => Array.from(view.container.querySelectorAll(".timeline-lane .slot-number"), n => `${n.closest(".worker-section")?.getAttribute("aria-label")} · ${n.textContent?.replace("Slot ", "S")}`);
  const expected = ["dev · S1", "dev · S2", "dev · S10", "mac-mini · S1", "mac-mini · S2"];
  expect(labels()).toEqual(expected);
  view.rerender(timeline([...claims].reverse()));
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

it("opens even a subpixel historical round by name and steps through each prior task once", () => {
  const past = ["earlier", "blink"].map(id => makeSnapshot(id, { status: "finished", claimedWorkerId: "a",
    slotId: "slot-1", claimReleasedAtMs: 98 }));
  const groups = [{ worker: makeWorker("a"), claims: [] }];
  const onOpen = vi.fn();
  const view = render(<SlotTimeline tasks={[past[1]]} groups={groups} onOpen={onOpen} />);
  fireEvent.click(view.getByRole("button", { name: /Slot 1 Task blink History · 37ms/ }));
  expect(onOpen).toHaveBeenCalledWith("blink", ["blink"]);
  expect(view.container.querySelector(".timeline-lane[data-task-id]")).toBeNull();
  view.rerender(<SlotTimeline tasks={past} groups={groups} onOpen={onOpen} />);
  fireEvent.click(view.getByRole("button", { name: /Latest · Task blink History · 2 tasks/ }));
  expect(onOpen).toHaveBeenLastCalledWith("blink", ["blink", "earlier"]);
});

it("shows the last recorded boundary for an offline claim outside the fitted window", () => {
  sample.clock = 3600000;
  const live = makeSnapshot("live", { status: "running", workerOnline: true, claimedWorkerId: "a", slotId: "slot-1",
    rounds: emptyRoundStats({ observed: 1, current: 1 }) });
  const idle = makeSnapshot("idle", { status: "idle", workerOnline: false, claimedWorkerId: "a", slotId: "slot-2",
    rounds: emptyRoundStats({ observed: 1 }) });
  const view = render(timeline([live, idle]));
  expect(view.getByText(/Round 1 ended at .*Before window/)).toBeTruthy();
  expect(view.container.querySelector('[data-state="Idle"]')).toBeNull();
});

it("keeps an all-offline Timeline on its last observed evidence instead of an empty live window", () => {
  sample.clock = 86_400_000;
  const offline = makeSnapshot("offline-old", { status: "running", workerOnline: false, claimedWorkerId: "a", slotId: "slot-1",
    rounds: emptyRoundStats({ observed: 1, current: 1 }) });
  const view = render(timeline([offline]));
  const axis = view.container.querySelector(".timeline-axis")!;
  expect(axis.textContent).not.toContain("now");
  expect(view.getByRole("button", { name: /Last observed Running.*End unknown/ })).toBeTruthy();
  expect(view.queryByText(/Before window/)).toBeNull();
});

it("restores offline claims and points after switching Auto-fit to 12h and back", () => {
  sample.clock = 86_400_000;
  const offline = makeSnapshot("offline-old", { status: "running", workerOnline: false, claimedWorkerId: "a", slotId: "slot-1",
    rounds: emptyRoundStats({ observed: 1, current: 1 }) });
  const view = render(timeline([offline]));
  const toolbar = within(view.container.querySelector<HTMLElement>(".timeline-tools")!);
  const laneIds = () => Array.from(view.container.querySelectorAll(".timeline-lane[data-task-id]"), n => n.getAttribute("data-task-id"));
  expect(laneIds()).toEqual(["offline-old"]);
  expect(toolbar.getByText(/^Last observed /)).toBeTruthy();
  expect(view.getByRole("button", { name: /Last observed Running.*End unknown/ })).toBeTruthy();
  const fittedAxis = view.container.querySelector(".timeline-axis")!.textContent;
  fireEvent.click(view.getByText("12h"));
  expect(laneIds()).toEqual(["offline-old"]);
  expect(toolbar.queryByText(/^Last observed /)).toBeNull();
  expect(view.getByText(/^Through now · .+ → /)).toBeTruthy();
  expect(view.getByText(/1 occupied slot retained · before this 12h window/)).toBeTruthy();
  expect(view.getByText(/Round 1 started at /)).toBeTruthy();
  expect(view.container.querySelector(".timeline-point")).toBeNull();
  fireEvent.click(view.getByText("Auto-fit"));
  expect(laneIds()).toEqual(["offline-old"]);
  expect(toolbar.getByText(/^Last observed /)).toBeTruthy();
  expect(view.getByRole("button", { name: /Last observed Running.*End unknown/ })).toBeTruthy();
  expect(view.container.querySelector(".timeline-point")).toBeTruthy();
  expect(view.container.querySelector(".timeline-axis")!.textContent).toBe(fittedAxis);
});

it("keeps earlier tasks reachable through a claimed slot row and its event menu", async () => {
  const past = ["earlier", "blink"].map(id => makeSnapshot(id, { status: "finished", claimedWorkerId: "a",
    slotId: "slot-1", claimReleasedAtMs: 98 }));
  const onOpen = vi.fn();
  const view = render(<SlotTimeline tasks={past} groups={[{ worker: makeWorker("a"), claims: [past[1]] }]} onOpen={onOpen} />);
  fireEvent.click(view.getByRole("button", { name: /Slot 1 Task blink/ }));
  expect(onOpen).toHaveBeenCalledWith("blink", ["blink", "earlier"]);
  expect(view.container.querySelector("button.timeline-event")).toBeNull();
  fireEvent.click(view.getByRole("button", {name: /Slot 1 · 2 events/}));
  fireEvent.click(await view.findByRole("menuitem", {name: /Task earlier/}));
  expect(onOpen).toHaveBeenLastCalledWith("earlier");
});

it("lets the same lane expose occupied idle time and its shorter execution separately", async () => {
  const task = makeSnapshot("interrupted", { status: "idle", workerOnline: true, claimedWorkerId: "a", slotId: "slot-1",
    rounds: emptyRoundStats({ observed: 1 }) });
  const view = render(timeline([task]));
  fireEvent.click(view.getByRole("button", { name: /Slot 1 · 2 events/ }));
  expect(await view.findByRole("menuitem", { name: /Round 1 · Idle .*70ms/ })).toBeTruthy();
  expect(view.getByRole("menuitem", { name: /Round 1 · Running .*29ms/ })).toBeTruthy();
});


it("fits the latest settled round when no live interval is available", () => {
  sample.clock = 86_400_000;
  const past = makeSnapshot("past-long", { status: "finished", claimedWorkerId: "a", slotId: "slot-1", claimReleasedAtMs: 2200000 });
  const view = render(<SlotTimeline tasks={[past]} groups={[{ worker: makeWorker("a"), claims: [] }]} />);
  const bar = view.container.querySelector<HTMLElement>('[data-state="Running"]')!;
  expect(bar.style.left).toBe("20%");
  expect(bar.style.width).toBe("80%");
  expect(view.getByText(/^Last observed /)).toBeTruthy();
  fireEvent.click(view.getByText("12h"));
  expect(view.container.querySelector(".slot-history")).toBeNull();
});

it("scrubs loaded intervals without treating gaps as idle or changing the selected task", () => {
  sample.clock = 3600000;
  const live = makeSnapshot("live", { status: "running", workerOnline: true, claimedWorkerId: "a", slotId: "slot-1",
    rounds: emptyRoundStats({ observed: 1, current: 1 }) });
  const view = render(timeline([live]));
  const slider = view.getByRole("slider", { name: "Inspect loaded slot intervals" });
  fireEvent.focus(slider);
  expect(view.getByText("Running · R1")).toBeTruthy();
  fireEvent.change(slider, { target: { value: "0" } });
  expect(slider.getAttribute("aria-valuetext")).toContain("0 running");
  expect(view.container.querySelector(".lane-reading")?.textContent).toBe("—");
  fireEvent.blur(slider);
  expect(view.container.querySelector(".timeline-crosshair")).toBeNull();
});
