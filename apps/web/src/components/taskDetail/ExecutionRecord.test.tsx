import {cleanup, fireEvent, render, screen} from "@testing-library/react";
import {afterEach, expect, it, vi} from "vitest";
import type {HubClient} from "../../api/client";
import type {ActivityItem, RoundSummary} from "../../api/types";
import {emptyRoundStats, makeDeliverable, makeTaskRecord} from "../../test/fixtures";
import {ExecutionRecord} from "./ExecutionRecord";

afterEach(cleanup);

function round(taskId: string, number: number, count: number | undefined, errorCount?: number): RoundSummary {
  return {number, taskId, startedAtMs: number * 100, endedAtMs: number * 100 + 90, reason: "closed", requestId: null,
    usage: null, completedSteps: 0, knownSteps: 0, hasResult: false, toolCallCount: count, toolErrorCount: errorCount};
}

const idleHistory = {
  rounds: [] as RoundSummary[], loading: false, loadingMore: false, error: null,
  hasMore: false, loadMore: vi.fn(), retry: vi.fn(), awaitingFirstPage: false,
};

function setup(count: number | undefined, activityCount = 4) {
  const task = makeTaskRecord("test", {status: "finished", rounds: emptyRoundStats({observed: 1, settled: 1}),activityCount});
  const items: ActivityItem[] = [undefined,1,2,1].map((roundNumber,seq) => ({seq,roundNumber,kind:"toolCall",data:{
    name:"Bash",category:"shell",status:"completed",input:{command:`line ${seq}\nsecond line`},output:`output ${seq}`,isError:seq===3,durationMs:10}}));
  const getTaskActivity = vi.fn(async () => ({items,nextSeq:null,truncated:false}));
  const openRound = vi.fn(), openActivity = vi.fn();
  render(<ExecutionRecord task={task} clientRef={{current: {getTaskActivity} as unknown as HubClient}} onCopyText={vi.fn()}
    openRound={openRound} openActivity={openActivity} history={{rounds:[round(task.id, 1, count)],loading:false,loadingMore:false,error:null,
      hasMore:false, loadMore:vi.fn(),retry:vi.fn(),awaitingFirstPage:false}} />);
  return {openRound,openActivity,getTaskActivity};
}

it("only reads calls on demand and never assigns unscoped or unrelated events to a round",async () => {
  const {getTaskActivity,openActivity} = setup(2);
  expect(getTaskActivity).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button",{name:/^Round 1/}));
  const error = await screen.findByRole("button",{name:/Tool reported error/});
  expect(document.querySelectorAll("[data-seq]")).toHaveLength(2);
  expect(document.querySelector('[data-seq="0"], [data-seq="2"]')).toBeNull();
  fireEvent.click(error);
  expect(screen.getByText("output 3")).toBeTruthy();
  fireEvent.click(screen.getByRole("button",{name:/All activity/}));
  expect(openActivity).toHaveBeenCalledOnce();
});

it("scales each call duration against every loaded call in the round", async () => {
  const task = makeTaskRecord("duration", {status: "finished", rounds: emptyRoundStats({observed: 1, settled: 1}), activityCount: 5});
  const durations = [100, 40, 20, 20, 20];
  const items: ActivityItem[] = durations.map((durationMs, i) => ({seq: i + 1, roundNumber: 1, kind: "toolCall", data: {
    name: "Bash", category: "shell", status: "completed", input: {command: `run ${i + 1}`}, output: "ok", durationMs}}));
  const getTaskActivity = vi.fn(async () => ({items, nextSeq: null, truncated: false}));
  render(<ExecutionRecord task={task} clientRef={{current: {getTaskActivity} as unknown as HubClient}} onCopyText={vi.fn()}
    openRound={vi.fn()} openActivity={vi.fn()} history={{...idleHistory, rounds: [round(task.id, 1, 5)]}} />);
  fireEvent.click(screen.getByRole("button", {name: /^Round 1/}));
  await screen.findByRole("button", {name: "Show all 5 loaded calls"});
  // Round span is 90ms; loaded total is 200ms, including hidden calls. 20ms is 10%, not 33% or 22%.
  const bar = document.querySelector('[data-seq="3"] .activity-duration-track i') as HTMLElement | null;
  expect(bar?.style.width).toBe("10%");
});

it("distinguishes missing telemetry from a measured zero", () => {
  setup(undefined);
  expect(screen.getByText("Calls unreported")).toBeTruthy();
});

it("leaves zero-call rounds readable without loading activity", () => {
  const {openRound,getTaskActivity} = setup(0,0);
  fireEvent.click(screen.getByRole("button",{name:/0 tool calls/}));
  expect(openRound).toHaveBeenCalledWith(1);
  expect(getTaskActivity).not.toHaveBeenCalled();
  expect(screen.queryByRole("button",{name:/All activity/})).toBeNull();
});

it("keeps a generic tool's full input available and copies the exact structured value", async () => {
  const task = makeTaskRecord("read", {status: "finished", rounds: emptyRoundStats({observed: 1, settled: 1}), activityCount: 1});
  const input = {file_path: "/tmp/example.ts", offset: 12, limit: 40};
  const items: ActivityItem[] = [{seq: 1, roundNumber: 1, kind: "toolCall", data: {
    name: "Read", category: "read", status: "completed", input, output: "file contents", durationMs: 4,
  }}];
  const copy = vi.fn();
  const getTaskActivity = vi.fn(async () => ({items, nextSeq: null, truncated: false}));
  render(<ExecutionRecord task={task} clientRef={{current: {getTaskActivity} as unknown as HubClient}} onCopyText={copy}
    openRound={vi.fn()} openActivity={vi.fn()} history={{...idleHistory, rounds: [round(task.id, 1, 1)]}} />);
  fireEvent.click(screen.getByRole("button", {name: /^Round 1/}));
  fireEvent.click(await screen.findByRole("button", {name: /Read.*expand/}));
  expect(screen.getByText("Input")).toBeTruthy();
  expect(screen.queryByText("Command")).toBeNull();
  fireEvent.click(screen.getByRole("button", {name: "Copy input"}));
  expect(copy).toHaveBeenCalledWith("Tool input", JSON.stringify(input, null, 2));
});

it("keeps a failed call without output honest and still offers its command", async () => {
  const task = makeTaskRecord("failed-call", {status: "failed", rounds: emptyRoundStats({observed: 1, settled: 1}), activityCount: 1});
  const items: ActivityItem[] = [{seq: 1, roundNumber: 1, kind: "toolCall", data: {
    name: "Bash", category: "shell", status: "completed", input: {command: "echo hello"}, isError: true, durationMs: 0,
  }}];
  const copy = vi.fn();
  const getTaskActivity = vi.fn(async () => ({items, nextSeq: null, truncated: false}));
  render(<ExecutionRecord task={task} clientRef={{current: {getTaskActivity} as unknown as HubClient}} onCopyText={copy}
    openRound={vi.fn()} openActivity={vi.fn()} history={{...idleHistory, rounds: [round(task.id, 1, 1)]}} />);
  fireEvent.click(screen.getByRole("button", {name: /^Round 1/}));
  fireEvent.click(await screen.findByRole("button", {name: /Tool reported error.*expand/}));
  expect(screen.getByText("The executor did not record output for this call.")).toBeTruthy();
  expect(document.querySelector('[data-io="input"] pre')?.textContent).toBe("echo hello");
  fireEvent.click(screen.getByRole("button", {name: "Copy command"}));
  expect(copy).toHaveBeenCalledWith("Command", "echo hello");
});

it("offers surrounding records from the expanded reported error with its seq", async () => {
  const task = makeTaskRecord("surrounding", {status: "failed", rounds: emptyRoundStats({observed: 1, settled: 1}), activityCount: 1});
  const items: ActivityItem[] = [{seq: 7, roundNumber: 1, kind: "toolCall", data: {
    name: "Bash", category: "shell", status: "completed", input: {command: "false"}, output: "reported failure", isError: true, durationMs: 1,
  }}];
  const getTaskActivity = vi.fn(async () => ({items, nextSeq: null, truncated: false}));
  const openActivity = vi.fn();
  render(<ExecutionRecord task={task} clientRef={{current: {getTaskActivity} as unknown as HubClient}}
    onCopyText={vi.fn()} openRound={vi.fn()} openActivity={openActivity}
    history={{...idleHistory, rounds: [round(task.id, 1, 1, 1)]}} />);
  expect(await screen.findByText("reported failure")).toBeTruthy();
  const error = screen.getByRole("button", {name: /Tool reported error/});
  fireEvent.click(error);
  expect(screen.queryByRole("button", {name: "View surrounding records"})).toBeNull();
  fireEvent.click(error);
  fireEvent.click(screen.getByRole("button", {name: "View surrounding records"}));
  expect(openActivity).toHaveBeenCalledWith(7);
});

it("keeps activity reachable when the Task has no loaded rounds", () => {
  const task = makeTaskRecord("activity-only", {status: "finished", activityCount: 2});
  const openActivity = vi.fn();
  render(<ExecutionRecord task={task} clientRef={{current: null}} onCopyText={vi.fn()}
    openRound={vi.fn()} openActivity={openActivity} history={idleHistory} />);
  expect(screen.getByText("No rounds available.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", {name: /All activity/}));
  expect(openActivity).toHaveBeenCalledOnce();
});

it("labels a partial Round page and loads more without implying it is complete", () => {
  const task = makeTaskRecord("paged", {status: "finished", rounds: emptyRoundStats({observed: 6, settled: 6}), activityCount: 1});
  const loadMore = vi.fn();
  render(<ExecutionRecord task={task} clientRef={{current: null}} onCopyText={vi.fn()}
    openRound={vi.fn()} openActivity={vi.fn()}
    history={{...idleHistory, rounds: [1,2,3,4].map(n => round(task.id, n, 1)), hasMore: true, loadMore}} />);
  expect(screen.getAllByRole("button", {name: /^Round /})).toHaveLength(3);
  expect(screen.getByText(/4 of 6 rounds loaded/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", {name: "Show all 4 loaded rounds"}));
  expect(screen.getAllByRole("button", {name: /^Round /})).toHaveLength(4);
  fireEvent.click(screen.getByRole("button", {name: "Load more"}));
  expect(loadMore).toHaveBeenCalledOnce();
});

it("renders nothing when a Task has neither Rounds nor Activity", () => {
  const view = render(<ExecutionRecord task={makeTaskRecord("empty", {status: "finished"})} clientRef={{current: null}}
    onCopyText={vi.fn()} openRound={vi.fn()} openActivity={vi.fn()} history={idleHistory} />);
  expect(view.container.firstChild).toBeNull();
});

it("opens the latest no-output round and its reliable first error, then keeps a manual collapse", async () => {
  const task = makeTaskRecord("no-output", {status: "failed", rounds: emptyRoundStats({observed: 2, settled: 2}), activityCount: 2});
  const items: ActivityItem[] = [1, 2].map(number => ({seq: number, roundNumber: number, kind: "toolCall", data: {
    name: "Bash", category: "shell", status: "completed", input: {command: `run ${number}`},
    output: `reported error ${number}`, isError: true, durationMs: 1}}));
  const getTaskActivity = vi.fn(async () => ({items, nextSeq: null, truncated: false}));
  const history = {rounds: [round(task.id, 1, 1, 1), round(task.id, 2, 1, 1)], loading: false, loadingMore: false,
    error: null, hasMore: false, loadMore: vi.fn(), retry: vi.fn(), awaitingFirstPage: false};
  const show = () => <ExecutionRecord task={task} clientRef={{current: {getTaskActivity} as unknown as HubClient}}
    onCopyText={vi.fn()} openRound={vi.fn()} openActivity={vi.fn()} history={history} />;
  const view = render(show());
  expect(await screen.findByText("reported error 2")).toBeTruthy();
  expect(screen.queryByText("reported error 1")).toBeNull();
  expect(screen.getByRole("button", {name: /^Round 2/}).getAttribute("aria-expanded")).toBe("true");
  fireEvent.click(screen.getByRole("button", {name: /^Round 2/}));
  expect(screen.queryByText("reported error 2")).toBeNull();
  expect(screen.getByRole("button", {name: /^Round 2/}).getAttribute("aria-expanded")).toBe("false");
  view.rerender(show());
  expect(screen.getByRole("button", {name: /^Round 2/}).getAttribute("aria-expanded")).toBe("false");
  expect(getTaskActivity).toHaveBeenCalledOnce();
});

it("keeps the default closed for no-output rounds without reported errors and for Tasks with output", () => {
  const noErrorTask = makeTaskRecord("no-error", {status: "failed", rounds: emptyRoundStats({observed: 1, settled: 1}), activityCount: 1});
  const getTaskActivity = vi.fn(async () => ({items: [], nextSeq: null, truncated: false}));
  const view = render(<ExecutionRecord task={noErrorTask} clientRef={{current: {getTaskActivity} as unknown as HubClient}}
    onCopyText={vi.fn()} openRound={vi.fn()} openActivity={vi.fn()}
    history={{...idleHistory, rounds: [round(noErrorTask.id, 1, 1, 0)]}} />);
  expect(screen.getByRole("button", {name: /^Round 1/}).getAttribute("aria-expanded")).toBe("false");
  expect(getTaskActivity).not.toHaveBeenCalled();
  view.unmount();

  const outputTask = makeTaskRecord("with-output", {status: "failed", rounds: emptyRoundStats({observed: 1, settled: 1}), activityCount: 1,
    deliverable: makeDeliverable({result: {markdown: "# Report", sha256: "a".repeat(64), recordedAtMs: 1}})});
  render(<ExecutionRecord task={outputTask} clientRef={{current: {getTaskActivity} as unknown as HubClient}}
    onCopyText={vi.fn()} openRound={vi.fn()} openActivity={vi.fn()}
    history={{...idleHistory, rounds: [round(outputTask.id, 1, 1, 1)]}} />);
  expect(screen.getByRole("button", {name: /^Round 1/}).getAttribute("aria-expanded")).toBe("false");
  expect(getTaskActivity).not.toHaveBeenCalled();
});
