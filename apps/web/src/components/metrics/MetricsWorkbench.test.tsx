import "@testing-library/jest-dom/vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../../api/client";
import type { RoundPage, SnapshotTaskSummary } from "../../api/types";
import { Dialog } from "../../shared/ui/Dialog";
import { deferred, emptyRoundStats, makeSnapshot, makeTaskRecord, makeWorker } from "../../test/fixtures";
import MetricsWorkbench from "./MetricsWorkbench";
import { Comparison, duration } from "./Comparison";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

const task = makeSnapshot("sample", { status: "finished", finishedAtMs: 50,
  rounds: emptyRoundStats({ settled: 2, observed: 2, activeMs: 20 }) });

function setup() {
  const client = new HubClient({ baseUrl: "" });
  const fetch = vi.fn(async () => Response.json({ spaceId: "general", generatedAtMs: 12345, tasks: { total: 1 },
    rounds: { total: 2, durationMs: { median: 599_800 } }, tokens: { cacheHitRate: .5 } }));
  vi.stubGlobal("fetch", fetch);
  const detail = makeTaskRecord(task.id, { ...task, claimedAtMs: 10 });
  detail.task.role = "dev";
  const read = vi.spyOn(client, "getTask").mockResolvedValue({ task: detail, related: [], relatedTruncated: false });
  const rounds = vi.spyOn(client, "getTaskRounds").mockImplementation(async (taskId, after) => ({
    rounds: [{ taskId, number: after ? 2 : 1, startedAtMs: after ? 20 : 10, endedAtMs: after ? 30 : 20,
      reason: "idle", usage: null, completedSteps: 0, knownSteps: 0, hasResult: false, requestId: null }],
    nextAfter: after ? null : 1,
  }));
  const messages = vi.spyOn(client, "listSpaceMessages").mockResolvedValue({ messages: [], nextCursor: null });
  return { client, fetch, read, rounds, messages };
}

function Harness({ client, spaceId = "general", tasks = [task], stale = false }: {
  client: HubClient; spaceId?: string; tasks?: SnapshotTaskSummary[]; stale?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLButtonElement>(null);
  return <>
    <button ref={ref} onClick={() => setOpen(true)}>Metrics</button>
    {open && <Dialog workbench label="Metrics" resolveFinalFocus={() => ref.current} onClose={() => setOpen(false)}>
      <MetricsWorkbench client={client} tasks={tasks} workers={[makeWorker("worker")]} spaceId={spaceId} stale={stale} />
    </Dialog>}
  </>;
}
const trigger = () => screen.getByRole("button", { name: "Metrics" });

it("only reads the chosen Space on open, follows round pages and restores focus on Escape", async () => {
  const { client, fetch, rounds, messages, read } = setup();
  render(<Harness client={client} tasks={[task, { ...task, id: "hidden", spaceId: "other" }]} />);
  expect(fetch).not.toHaveBeenCalled();
  expect(messages).not.toHaveBeenCalled();
  const opener = trigger();
  opener.focus();
  fireEvent.click(opener);
  await screen.findByText("Time to finish");
  expect(screen.getByText(/10m round P50/)).toBeVisible();
  expect(read).toHaveBeenCalledTimes(1);
  expect(fetch).toHaveBeenCalledWith(expect.stringContaining("/v1/stats/usage?spaceId=general"), expect.anything());
  expect(messages).toHaveBeenCalledWith("general", null, expect.any(AbortSignal), 50);
  expect(rounds).toHaveBeenLastCalledWith("sample", 1, 100, expect.any(AbortSignal));
  const dev = screen.getByRole("button", { name: /dev n=1/ });
  const chart = screen.getByRole("group");
  act(() => dev.focus());
  fireEvent.mouseMove(within(chart).getByRole("button", { name: /All roles/ }));
  expect(screen.getByRole("complementary")).toHaveTextContent("All roles");
  fireEvent.mouseLeave(chart);
  expect(screen.getByRole("complementary")).toHaveTextContent("dev");
  fireEvent.click(dev);
  const records = screen.getByRole("region", { name: "Selected records" });
  expect(within(records).getByText("sample")).toBeVisible();
  expect(dev).toHaveAttribute("aria-controls", records.id);
  expect(within(records).getByRole("heading")).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(dev).toHaveFocus();
  expect(dev).toHaveAttribute("aria-expanded", "false");
  expect(records).not.toBeInTheDocument();
  fireEvent.keyDown(screen.getByRole("tab", { name: "Wall time" }), { key: "ArrowRight" });
  expect(screen.getByRole("tab", { name: "Rounds" })).toHaveFocus();
  expect(screen.getByText(/2 of 2 settled/)).toBeVisible();
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  await waitFor(() => expect(opener).toHaveFocus());
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

it("keeps the selected role and exact task reading when a refresh changes the order", async () => {
  const { client, read } = setup();
  const other = { ...task, id: "other", createdAtMs: 2, finishedAtMs: 65_432, role: "review" };
  read.mockImplementation(async id => ({ task: makeTaskRecord(id, { claimedAtMs: 10 }), related: [], relatedTruncated: false }));
  const dev = { ...task, role: "dev" };
  const view = render(<Harness client={client} tasks={[other, dev]} />);
  fireEvent.click(trigger());
  const plot = await screen.findByRole("slider");
  expect(plot).toHaveAttribute("aria-valuetext", "other · Queue 8 ms · Active 20 ms · Wait 65,402 ms");
  fireEvent.keyDown(plot, { key: "End" });
  expect(plot).toHaveAttribute("aria-valuenow", "2");
  const row = screen.getByRole("button", { name: /dev n=1/ });
  act(() => row.focus());
  fireEvent.click(row, { detail: 1 });
  expect(row).toHaveFocus();
  const newest = { ...other, id: "newest", role: "dev-codex", createdAtMs: 3, finishedAtMs: 99_999 };
  view.rerender(<Harness client={client} tasks={[newest, other, dev]} />);
  fireEvent.click(screen.getByRole("button", { name: "Refresh metrics" }));
  await waitFor(() => expect(plot).toHaveAttribute("aria-valuemax", "3"));
  expect(plot).toHaveAttribute("aria-valuenow", "3");
  expect(plot).toHaveAttribute("aria-valuetext", "sample · Queue 9 ms · Active 20 ms · Wait 20 ms");
  expect(row).toHaveAttribute("aria-pressed", "true");
  expect(screen.getByRole("region", { name: "Selected records" })).toHaveTextContent("sample");
  vi.spyOn(plot, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 300, 144));
  fireEvent(plot, new MouseEvent("pointermove", { bubbles: true, clientX: 25 }));
  expect(plot).toHaveAttribute("aria-valuenow", "1");
  fireEvent.keyDown(plot, { key: "ArrowLeft" });
  expect(plot).toHaveAttribute("aria-valuenow", "2");
});

it("does not announce a refresh while the first empty Space read is pending", async () => {
  const { client, messages } = setup();
  const pending = deferred<Awaited<ReturnType<typeof client.listSpaceMessages>>>();
  messages.mockReturnValue(pending.promise);
  render(<Harness client={client} tasks={[]} />);
  fireEvent.click(trigger());
  await screen.findByText(/Space totals/);
  expect(screen.getByText(/Loading task timings/)).toBeVisible();
  expect(screen.queryByText(/previous readings/)).toBeNull();
  pending.resolve({ messages: [], nextCursor: null });
  expect(await screen.findByText(/No sampled tasks available/)).toBeVisible();
});

it("keeps the snapshot role on partial detail reads", async () => {
  const { client, read } = setup();
  read.mockRejectedValue(new Error());
  render(<Harness client={client} tasks={[{ ...task, role: "dev-codex" }]} />);
  fireEvent.click(trigger());
  await screen.findByText(/Partial reads/);
  fireEvent.click(screen.getByRole("tab", { name: "Efficiency" }));
  expect(within(screen.getByRole("group")).getByText("dev-codex")).toBeVisible();
});

it("draws only measured ratios, even for a single or constant sample", () => {
  const chart = (values: (number | null)[]) => <Comparison label="Role" columns={[
    { label: "Active", format: duration }, { label: "Uncached" }, { label: "Cache hit", ratioInk: "cache" },
  ]} rows={values.map((value, i) => ({ name: `Role ${i}`, values: [100 * i, i, value], facts: [] }))} />;
  const view = render(chart([0.9673]));
  expect(view.container.querySelector("rect")).toHaveAttribute("width", "96.73%");
  view.rerender(chart([0.9673, 0.9673, 0, null]));
  const rows = screen.getAllByRole("button");
  expect(rows.map(row => row.querySelector("rect")?.getAttribute("width"))).toEqual(["96.73%", "96.73%", "0%", undefined]);
  expect(view.container.querySelectorAll("svg")).toHaveLength(3);
  expect(rows[3]).toHaveTextContent("Cache hit —");
});

it("distinguishes unknown, stale and partial observations, and refreshes only by request", async () => {
  const { client, fetch, messages, read, rounds } = setup();
  fetch.mockRejectedValue(new Error());
  messages.mockRejectedValue(new Error());
  read.mockRejectedValue(new Error());
  rounds.mockRejectedValue(new Error());
  const view = render(<Harness client={client} stale />);
  fireEvent.click(trigger());
  expect(await screen.findByText(/Partial reads/)).toHaveTextContent("0/2 settled");
  expect(screen.getByText(/Stale snapshot/)).toBeVisible();
  expect(screen.getByText(/Space usage unavailable/)).toBeVisible();
  fireEvent.click(screen.getByRole("tab", { name: "Rework" }));
  expect(screen.getByText("Space messages unavailable.")).toBeVisible();
  fireEvent.click(screen.getByRole("tab", { name: "Efficiency" }));
  expect(within(screen.getByRole("group")).getByText("Unspecified")).toBeVisible();
  view.rerender(<Harness client={client} tasks={[]} />);
  expect(messages).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByRole("button", { name: "Refresh metrics" }));
  expect(await screen.findByText(/No tasks in this Space/)).toBeVisible();
  expect(messages).toHaveBeenCalledTimes(2);
});

it("reloads Round history when usage changes without a new settlement or timestamp", async () => {
  const { client, rounds } = setup();
  const view = render(<Harness client={client} />);
  fireEvent.click(trigger());
  await screen.findByText("Time to finish");
  expect(rounds).toHaveBeenCalledTimes(2);
  const usage = { inputTokens: 10, outputTokens: 5, reasoningTokens: null, cacheReadTokens: null, cacheWriteTokens: null };
  view.rerender(<Harness client={client} tasks={[{ ...task, rounds: { ...task.rounds, usage } }]} />);
  fireEvent.click(screen.getByRole("button", { name: "Refresh metrics" }));
  await waitFor(() => expect(rounds).toHaveBeenCalledTimes(4));
});

it("aborts outstanding reads on dismissal and does not launch a continuation", async () => {
  const { client, rounds } = setup();
  const pending = deferred<RoundPage>();
  rounds.mockReturnValue(pending.promise);
  render(<Harness client={client} />);
  fireEvent.click(trigger());
  await waitFor(() => expect(rounds).toHaveBeenCalledTimes(1));
  expect(screen.getByText(/Loading task timings/)).toBeVisible();
  fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
  await waitFor(() => expect(rounds.mock.calls[0][3]?.aborted).toBe(true));
  pending.resolve({ rounds: [], nextAfter: 1 });
  expect(rounds).toHaveBeenCalledTimes(1);
});

it("bounds the sample and refuses mismatched detail and round identities", async () => {
  const { client, read, rounds } = setup();
  const unrelated = makeTaskRecord("another", { claimedAtMs: 5 });
  unrelated.task.role = "other-space";
  read.mockResolvedValue({ task: unrelated, related: [], relatedTruncated: false });
  rounds.mockResolvedValue({ rounds: [{ taskId: "another", number: 1, startedAtMs: 1, endedAtMs: 2,
    reason: "idle", usage: null, requestId: null, completedSteps: 0, knownSteps: 0, hasResult: false }], nextAfter: 1 });
  const backlog = Array.from({ length: 200 }, (_, i) => makeSnapshot(`q${i}`, { createdAtMs: i + 2 }));
  render(<Harness client={client} tasks={[task, ...backlog, { ...task, createdAtMs: 300, id: "new" }]} />);
  fireEvent.click(trigger());
  expect(await screen.findByText(/Partial reads/)).toHaveTextContent("1 task details unavailable · 0/2");
  expect(screen.getByText(/Partial · 200 sampled from 202 loaded/)).toBeVisible();
  expect(read).toHaveBeenCalledTimes(1);
  expect(read).toHaveBeenCalledWith("new", expect.anything());
  expect(rounds).toHaveBeenCalledTimes(1);
  expect(screen.queryByText("other-space")).not.toBeInTheDocument();
});
