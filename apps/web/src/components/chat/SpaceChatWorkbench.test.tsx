import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { HubClient } from "../../api/client";
import { DispatchProvider } from "../../state/DispatchContext";
import { useSpaceFeed } from "../../state/useSpaceFeed";
import { deferred, makeSnapshot } from "../../test/fixtures";
import { SpaceChatWorkbench } from "./SpaceChatWorkbench";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

it("keeps the draft and selection while offline or sending and blocks repeated submits", async () => {
  const sent = deferred<never>();
  const postSpaceMessage = vi.fn<HubClient["postSpaceMessage"]>(() => sent.promise);
  const client = { listSpaceMessages: async () => ({ messages: [], nextCursor: null }), postSpaceMessage } as unknown as HubClient;
  function Chat({ connected }: { connected: boolean }) {
    const feed = useSpaceFeed(client, "draft", connected, 0, true);
    return <SpaceChatWorkbench clientRef={{ current: client }} spaceId="draft" feed={feed} canPost workers={[]}
      onCopyText={vi.fn()} fallbackRef={{ current: null }} onOpenTask={vi.fn()} onClose={vi.fn()} />;
  }
  const view = render(<Chat connected />);
  const input = await view.findByRole("textbox", { name: "Message draft" }) as HTMLTextAreaElement;
  input.focus();
  fireEvent.change(input, { target: { value: "Review logs" } });
  input.setSelectionRange(7, 11);
  const send = () => fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
  view.rerender(<Chat connected={false} />);
  expect(input.readOnly).toBe(true);
  send();
  expect(postSpaceMessage).not.toHaveBeenCalled();
  view.rerender(<Chat connected />);
  send();
  expect(view.getByRole("button", { name: "Sending…" }).hasAttribute("disabled")).toBe(true);
  expect(input.readOnly).toBe(true);
  send();
  expect(postSpaceMessage).toHaveBeenCalledOnce();
  sent.reject(new Error("Message refused"));
  await view.findByText("Message refused");
  expect(input.readOnly).toBe(false);
  expect(document.activeElement).toBe(input);
  expect([input.value, input.selectionStart, input.selectionEnd]).toEqual(["Review logs", 7, 11]);
  view.unmount();
  const reopened = render(<Chat connected />);
  const restored = await reopened.findByDisplayValue("Review logs");
  fireEvent.keyDown(restored, { key: "Enter", ctrlKey: true });
  await reopened.findByText("Message refused");
  expect(postSpaceMessage.mock.calls[1][2]).toBe(postSpaceMessage.mock.calls[0][2]);
  fireEvent.change(restored, { target: { value: "Another request" } });
  fireEvent.keyDown(restored, { key: "Enter", ctrlKey: true });
  await reopened.findByText("Message refused");
  expect(postSpaceMessage.mock.calls[2][2]).not.toBe(postSpaceMessage.mock.calls[0][2]);
});

it("keeps Hub receipts separate from author tags and restores the full-width ledger at 768px", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(max-width: 768px)" }));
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
  const close = vi.fn();
  function Chat() {
    const feed = useSpaceFeed(client, "team", true, 0, true);
    return <DispatchProvider tasks={tasks} client={null} connected={false} byWorker={false} feed={feed} inspect={vi.fn()}>
      <SpaceChatWorkbench clientRef={clientRef} spaceId="team" feed={feed} canPost workers={[]}
        onCopyText={vi.fn()} fallbackRef={{ current: null }} onOpenTask={locate} onClose={close} />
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
  expect(close).toHaveBeenCalledOnce();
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
        { target: "task:offline", outcome: "rejected" }, { target: "owner", outcome: "inbox" }] },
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
  expect(notice.querySelector(".chat-connector")?.getAttribute("viewBox")).toBe("0 0 36 18");
  expect(mixed.querySelector(".chat-connector")?.getAttribute("viewBox")).toBe("0 0 36 40");
  const connector = (row: HTMLElement) => row.querySelector('.chat-connector[aria-hidden="true"] path')?.getAttribute("d");
  expect(connector(notice)).toBeTruthy();
  expect(connector(mixed)).toBeTruthy();
  expect(connector(mixed)).not.toBe(connector(notice));
  for (const target of ["@task:absent", "@task:offline"]) {
    const row = within(mixed).getByText(target).parentElement!;
    const rejected = within(row).getByText("Rejected");
    expect(rejected.querySelector('svg[aria-hidden="true"] path[d]')).toBeTruthy();
  }
  expect(within(mixed).getByText("appended").parentElement?.textContent).toContain("@dev");
  expect(mixed.querySelectorAll("[data-outcome]")).toHaveLength(4);
  fireEvent.click(view.getByRole("button", { name: "Search loaded messages" }));
  fireEvent.change(view.getByRole("searchbox"), { target: { value: sha.slice(-12) } });
  expect(view.getByText(sha)).toBeTruthy();
  expect(view.getByRole("button", { name: "Load older messages" })).toBeTruthy();
  fireEvent.click(within(mixed).getByRole("button", { name: /In Inbox/ }));
  expect(inbox).toHaveBeenCalledWith("b");
  fireEvent.click(within(mixed).getByRole("button", { name: "Locate recipient @dev" }));
  expect(locate).toHaveBeenCalledWith("dev");
});

it("seeks the matching line in a tall message and keeps both reading anchors across a prepend", async () => {
  const base = { spaceId: "team", senderKind: "admin", visibility: "space", mentions: [], deliveries: [], inInbox: false };
  const client = { listSpaceMessages: vi.fn()
    .mockResolvedValueOnce({ messages: [
      { ...base, id: "start", createdAtMs: 2, markdown: "Start" },
      { ...base, id: "long", createdAtMs: 3, markdown: "Report\n\nFinal Evidence" },
    ], nextCursor: "older" })
    .mockResolvedValueOnce({ messages: [{ ...base, id: "old", createdAtMs: 1, markdown: "Older" }], nextCursor: null }),
  } as unknown as HubClient;
  function Chat() {
    const feed = useSpaceFeed(client, "team", true, 0, true);
    return <DispatchProvider tasks={[]} client={null} connected={false} byWorker={false} feed={feed} inspect={vi.fn()}>
      <SpaceChatWorkbench clientRef={{ current: client }} spaceId="team" feed={feed} canPost={false} workers={[]}
        onCopyText={vi.fn()} fallbackRef={{ current: null }} onOpenTask={vi.fn()} onClose={vi.fn()} />
    </DispatchProvider>;
  }
  const view = render(<Chat />);
  const log = view.getByRole("log");
  const [start, tall] = await view.findAllByRole("article");
  await view.findByText("Final Evidence");
  Object.defineProperty(log, "clientHeight", { value: 200 });
  Object.defineProperty(tall, "offsetHeight", { value: 800 });
  const added = () => log.querySelector('[data-message="old"]') ? 400 : 0;
  start.getBoundingClientRect = () => new DOMRect(0, added() + 50 - log.scrollTop, 300, 50);
  tall.getBoundingClientRect = () => new DOMRect(0, added() + 100 - log.scrollTop, 300, 800);
  const range = Object.assign(document.createRange(), { getBoundingClientRect: () => new DOMRect(0, 650, 80, 20) });
  vi.spyOn(document, "createRange").mockReturnValue(range);

  log.scrollTop = 120;
  fireEvent.click(view.getByLabelText("Search loaded messages"));
  const input = view.getByRole("searchbox");
  fireEvent.change(input, { target: { value: "evidence" } });
  expect(range.toString()).toBe("Evidence");
  expect(log.scrollTop).toBe(670);
  expect(document.activeElement).toBe(input);
  log.scrollTop = 0;
  fireEvent.click(view.getByText("Load older messages"));
  await view.findByText("Older");
  expect(log.scrollTop).toBe(400);
  fireEvent.keyDown(input, { key: "Escape" });
  expect(log.scrollTop).toBe(520);
  expect(document.activeElement).toBe(view.getByLabelText("Search loaded messages"));
});
