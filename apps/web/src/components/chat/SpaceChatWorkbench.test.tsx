import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { HubClient } from "../../api/client";
import { DispatchProvider } from "../../state/DispatchContext";
import { useSpaceFeed } from "../../state/useSpaceFeed";
import { makeSnapshot } from "../../test/fixtures";
import { SpaceChatWorkbench } from "./SpaceChatWorkbench";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

it("keeps Hub receipts separate from author tags and resumes mobile search after locating a Task", async () => {
  vi.stubGlobal("matchMedia", () => ({ matches: true }));
  const tasks = [makeSnapshot("dev", { handle: "dev", spaceId: "team", status: "running" })];
  const outcomes = ["appended", "skipped_finished", "rejected", "inbox", "attention", "rate_limited"];
  const messages = outcomes.map((outcome, index) => ({
    id: `msg${index}`, spaceId: "team", senderKind: "task", taskId: "dev", visibility: "space",
    createdAtMs: index, markdown: "[approved] review", mentions: ["owner"], inInbox: outcome === "inbox",
    deliveries: [{ target: "owner", outcome }],
  }));
  const client = { listSpaceMessages: vi.fn().mockResolvedValue({ messages: messages.reverse(), nextCursor: null }) } as unknown as HubClient;
  const clientRef = { current: client };
  const locate = vi.fn();
  function Chat() {
    const feed = useSpaceFeed(client, "team", true, 0, true);
    return <DispatchProvider tasks={tasks} client={null} connected={false} byWorker={false} feed={feed} inspect={vi.fn()}>
      <SpaceChatWorkbench clientRef={clientRef} spaceId="team" feed={feed} canPost workers={[]}
        onCopyText={vi.fn()} fallbackRef={{ current: null }} onOpenTask={locate} onClose={vi.fn()} />
    </DispatchProvider>;
  }
  const view = render(<Chat />);
  const rows = await view.findAllByRole("article");
  outcomes.forEach((outcome, index) => {
    expect(within(rows[index]).getByText("Approved")).toBeTruthy();
    expect(within(rows[index]).getByText(outcome === "rejected" ? "Rejected" : outcome.replaceAll("_", " "))).toBeTruthy();
  });
  expect(view.queryByRole("listbox")).toBeNull();
  fireEvent.click(view.getByLabelText("Search loaded messages"));
  fireEvent.change(view.getByRole("searchbox"), { target: { value: "review" } });
  fireEvent.click(view.getByLabelText("Next match"));
  view.getByRole("log").scrollTop = 85;
  fireEvent.click(within(rows[1]).getByRole("button", { name: "@dev" }));
  expect(locate).toHaveBeenCalledWith("dev");
  view.unmount();
  const back = render(<Chat />);
  await back.findByText("2 / 6");
  expect(back.getByDisplayValue("review")).toBeTruthy();
  expect(back.getByRole("log").scrollTop).toBe(85);
});

it("pairs simultaneous deliveries with each recipient independently of folding and loaded search", async () => {
  const tasks = [makeSnapshot("dev", { handle: "dev", spaceId: "team", status: "running" })];
  const base = { spaceId: "team", senderKind: "admin", visibility: "space", createdAtMs: 90, mentions: [], inInbox: false };
  const sha = "ab".repeat(20);
  const messages = [
    { ...base, id: "a", markdown: "Notice", deliveries: [] },
    { ...base, id: "b", markdown: `[approved] head ${sha} ${"审阅 evidence ".repeat(50)}`, inInbox: true,
      deliveries: [{ target: "task:dev", outcome: "appended" }, { target: "task:absent", outcome: "rejected" },
        { target: "owner", outcome: "inbox" }] },
  ];
  const client = { listSpaceMessages: vi.fn().mockResolvedValue({ messages, nextCursor: "older" }) } as unknown as HubClient;
  const locate = vi.fn(), inbox = vi.fn();
  function Chat() {
    const feed = useSpaceFeed(client, "team", true, 0, true);
    return <DispatchProvider tasks={tasks} client={null} connected={false} byWorker={false} feed={feed} inspect={vi.fn()}>
      <SpaceChatWorkbench clientRef={{ current: client }} spaceId="team" feed={feed} canPost={false} workers={[]}
        onCopyText={vi.fn()} fallbackRef={{ current: null }} onOpenTask={locate} onOpenInbox={inbox} onClose={vi.fn()} />
    </DispatchProvider>;
  }
  const view = render(<Chat />);
  const [notice, mixed] = await view.findAllByRole("article");
  expect(within(notice).getByText("No delivery")).toBeTruthy();
  expect(notice.querySelector("svg")?.getAttribute("viewBox")).toBe("0 0 36 18");
  expect(mixed.querySelector("svg")?.getAttribute("viewBox")).toBe("0 0 36 40");
  const rejected = within(mixed).getByText("Rejected");
  expect(rejected.parentElement?.textContent).toContain("@task:absent");
  expect(rejected.querySelector("svg")).toBeTruthy();
  expect(mixed.querySelectorAll("[data-outcome]")).toHaveLength(3);
  fireEvent.click(view.getByRole("button", { name: "Search loaded messages" }));
  fireEvent.change(view.getByRole("searchbox"), { target: { value: sha.slice(-12) } });
  expect(view.getByText(sha)).toBeTruthy();
  expect(view.getByRole("button", { name: "Load older messages" })).toBeTruthy();
  fireEvent.click(within(mixed).getByRole("button", { name: /In Inbox/ }));
  expect(inbox).toHaveBeenCalledWith("b");
  fireEvent.click(within(mixed).getByRole("button", { name: "Locate recipient @dev" }));
  expect(locate).toHaveBeenCalledWith("dev");
});
