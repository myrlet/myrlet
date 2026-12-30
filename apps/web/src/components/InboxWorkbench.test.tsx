import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { InboxMessage } from "../api/types";
import { makeSnapshot, makeWorker } from "../test/fixtures";
import { TaskClockProvider } from "../state/TaskClockContext";
import { InboxWorkbench } from "./InboxWorkbench";

afterEach(cleanup);
const worker = makeWorker("studio", { name: "Studio" });
const first: InboxMessage = {
  id: "one", senderWorkerId: worker.workerId, taskId: "linked-task", createdAtMs: 1000, readAtMs: null, markdown: "# Handoff\n\nReview [notes](https://example.org) and ![chart](https://example.org/image)",
};
const second = { ...first, id: "two", taskId: "other-task", markdown: "Independent message", readAtMs: 2500 };

function messageButtons() {
  return within(screen.getByRole("navigation", { name: "Messages" })).getAllByRole("button")
    .filter(button => button.hasAttribute("data-message"));
}

function open(hasMore = false) {
  const toggleRead = vi.fn();
  const onOpenTask = vi.fn();
  const view = (messages: InboxMessage[], connected = true) => (
    <InboxWorkbench workers={[worker]} tasks={[makeSnapshot("linked-task", { title: "Release notes" })]}
      connected={connected} fallbackRef={{ current: null }} onOpenTask={onOpenTask} onClose={vi.fn()}
      inbox={{ messages, hasUnread: messages.some(m => m.readAtMs === null), olderMatch: false, loading: false, marker: null, error: null, load: vi.fn(), hasMore, toggleRead }} />
  );
  const { rerender } = render(view([first, second]));
  return { toggleRead, onOpenTask, update: (messages: InboxMessage[], connected = true) => rerender(view(messages, connected)) };
}

it("reads safe Markdown without changing the marker and only follows an explicit task", async () => {
  const { toggleRead, onOpenTask } = open();
  const [article] = screen.getAllByRole("article");
  expect(await screen.findByText("Independent message")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Shared Unread" }).getAttribute("aria-description")).toContain("1 loaded");
  const link = await within(article).findByRole("link", { name: /notes/ });
  expect(link.getAttribute("rel")).toContain("noreferrer");
  expect(article.querySelector("img")).toBeNull();
  expect(toggleRead).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Open task Release notes" }));
  expect(onOpenTask).toHaveBeenCalledWith(first.taskId);
  fireEvent.click(screen.getByRole("button", { name: "Mark read for all" }));
  expect(toggleRead).toHaveBeenCalledWith(first);
  fireEvent.click(screen.getByRole("button", { name: /Independent message/ }));
  expect(screen.getByRole("button", { name: "Open task other-task" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Mark unread for all" })).toBeTruthy();
});

it("returns focus to All when toggling off Shared Unread without marking messages", () => {
  const { toggleRead } = open();
  const unread = screen.getByRole("button", { name: "Shared Unread" });
  unread.focus();
  fireEvent.click(unread);
  expect(unread.getAttribute("aria-pressed")).toBe("true");
  fireEvent.click(unread);
  const all = screen.getByRole("button", { name: "All" });
  expect(all.getAttribute("aria-pressed")).toBe("true");
  expect(document.activeElement).toBe(all);
  expect(toggleRead).not.toHaveBeenCalled();
});

it("removes the shared marker action from the keyboard path while disconnected", () => {
  const { update } = open();
  fireEvent.click(messageButtons()[0]);
  update([first, second], false);
  expect((screen.getByRole("button", { name: "Mark read for all" }) as HTMLButtonElement).disabled).toBe(true);
});

it("only collapses messages longer than 500 characters and expands independently", async () => {
  const { update, toggleRead } = open();
  const limit = "a".repeat(499) + "🌱";
  update([{ ...first, markdown: limit }, { ...second, markdown: limit + "b" }]);
  expect(await screen.findByText(limit)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Show more" }));
  expect(await screen.findByText(limit + "b")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Show less" }));
  expect(screen.queryByText(limit + "b")).toBeNull();
  expect(toggleRead).not.toHaveBeenCalled();
});

it("groups semantic notices separately from decisions and history", async () => {
  queue([{ ...first, markdown: "@owner [merged] PR #482 merged" }, second, pending,
    { ...pending, id: "old", withdrawnAtMs: 1 }]);
  const notices = screen.getByRole("button", { name: "Notices" });
  expect(notices.textContent).toContain("2");
  fireEvent.click(notices);
  expect(messageButtons()).toHaveLength(2);
  expect(messageButtons()[0].textContent).toContain("Merged");
  expect(await screen.findByText(/@owner PR/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "History" }));
  expect(messageButtons()).toHaveLength(1);
  expect(screen.getByText(/Decision withdrawn/)).toBeTruthy();
});

it("retains the selected message, scroll and keyboard target through an insertion", async () => {
  const { update, toggleRead } = open();
  fireEvent.click(messageButtons()[0]);
  await screen.findByRole("heading", { name: "Handoff" });
  const rows = messageButtons();
  act(() => rows[0].focus());
  fireEvent.keyDown(rows[0], { key: "ArrowDown" });
  expect(document.activeElement).toBe(rows[1]);
  const content = screen.getAllByRole("article")[1];
  const port = screen.getByRole("navigation", { name: "Messages" });
  port.scrollTop = 320;
  // The row moves relative to the list. Its own button stays at offset zero.
  Object.defineProperty(rows[1].parentElement!, "offsetTop", { get: () => port.querySelectorAll("[data-message]").length === 3 ? 86 : 0 });
  update([{ ...first, id: "new" }, first, second], false);
  expect(screen.getAllByRole("article")[2]).toBe(content);
  expect(port.scrollTop).toBe(406);
  expect(document.activeElement).toBe(rows[1]);
  fireEvent.keyDown(content, { key: "ArrowUp" });
  expect(rows[1].getAttribute("aria-current")).toBe("true");
  fireEvent.click(screen.getByRole("button", { name: "Mark unread for all" }));
  expect(toggleRead).not.toHaveBeenCalled();
  update([first, { ...second, readAtMs: null }]);
  expect(await within(content).findByText("Independent message")).toBeTruthy();
  expect(screen.getAllByRole("button", { name: "Mark read for all" })).toHaveLength(2);
});

it("keeps one message in the tab order and supports unmodified Home and End", () => {
  open();
  const [a, b] = messageButtons();
  expect([a.tabIndex, b.tabIndex]).toEqual([0, -1]);
  act(() => a.focus());
  fireEvent.keyDown(a, { key: "End", shiftKey: true });
  expect(document.activeElement).toBe(a);
  fireEvent.keyDown(a, { key: "End" });
  expect([a.tabIndex, b.tabIndex]).toEqual([-1, 0]);
  expect(document.activeElement).toBe(b);
  fireEvent.keyDown(b, { key: "Home" });
  expect(document.activeElement).toBe(a);
  expect(a.getAttribute("aria-current")).toBe("true");
});

it("retains the message being read in the unread view until the operator moves on", async () => {
  const { update } = open();
  fireEvent.click(screen.getByRole("button", { name: "Shared Unread" }));
  const list = within(screen.getByRole("navigation", { name: "Messages" }));
  expect(messageButtons()).toHaveLength(1);
  fireEvent.click(messageButtons()[0]);
  const content = screen.getAllByRole("article")[0];
  const port = screen.getByRole("navigation", { name: "Messages" });
  port.scrollTop = 280;
  update([{ ...first, readAtMs: 4 }, { ...second, readAtMs: null }]);
  expect(messageButtons()).toHaveLength(2);
  expect(screen.getAllByRole("article")[0]).toBe(content);
  expect(port.scrollTop).toBe(280);
  fireEvent.click(list.getByRole("button", { name: /Independent message/ }));
  expect(messageButtons()).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "Shared Unread" }));
  expect(messageButtons()).toHaveLength(2);
  expect(list.getByRole("button", { name: /Independent message/ }).getAttribute("aria-current")).toBe("true");
});

it("distinguishes unread filter misses on partial pages from a fully read inbox", () => {
  const { update } = open(true);
  update([second]);
  fireEvent.click(screen.getByRole("button", { name: "Shared Unread" }));
  expect(screen.getByText("No unread messages")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Load older messages" })).toBeTruthy();
  update([second, first]);
  fireEvent.click(messageButtons()[0]);
  expect(screen.getByRole("button", { name: "Open task Release notes" })).toBeTruthy();
});

it("uses the Worker OS glyph and accessible name in the Inbox", () => {
  const osWorker = makeWorker("linux-worker", {
    name: "Linux box",
    inventory: { slots: 2, capabilities: [], executors: [], osFamily: "linux" },
  });
  const message = { ...first, senderWorkerId: osWorker.workerId, taskId: "task-id" };
  render(<InboxWorkbench workers={[osWorker]} tasks={[]} connected fallbackRef={{ current: null }}
    onOpenTask={vi.fn()} onClose={vi.fn()}
    inbox={{ messages: [message], hasUnread: true, olderMatch: false, loading: false, marker: null, error: null, load: vi.fn(), hasMore: false, toggleRead: vi.fn() }} />);
  const marks = screen.getAllByRole("img", { name: "Linux operating system" });
  expect(marks.length).toBeGreaterThan(0);
  expect(marks.every(mark => mark.getAttribute("data-os") === "linux")).toBe(true);
});

it("leads with the message and keeps task identity and the sending Worker accessible", () => {
  const { onOpenTask } = open();
  const rows = messageButtons();
  expect(rows[0].textContent).toContain("Studio");
  expect(rows[0].getAttribute("aria-label")).toContain("Release notes");
  const article = screen.getAllByRole("article")[1];
  expect(within(article).getByText("#r-task")).toBeTruthy();
  expect(article.textContent?.match(/#r-task/g)).toHaveLength(1);
  expect(rows[1].textContent).not.toContain("#r-task");
  fireEvent.click(screen.getByRole("button", { name: "Open task other-task" }));
  expect(onOpenTask).toHaveBeenCalledWith("other-task");
});

it("releases a read message on deselection and focuses the next unread row or the filter", () => {
  const { update } = open();
  const unread = { ...second, readAtMs: null };
  update([first, unread]);
  const filter = screen.getByRole("button", { name: "Shared Unread" });
  fireEvent.click(filter);
  fireEvent.click(screen.getByRole("button", { name: /Handoff/ }));
  update([{ ...first, readAtMs: 3 }, unread]);
  fireEvent.click(messageButtons()[0]);
  expect(screen.queryByRole("button", { name: /Handoff/ })).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: /Independent message/ }));
  fireEvent.click(document.activeElement!);
  update([second]);
  fireEvent.click(messageButtons()[0]);
  expect(screen.getByText("No unread messages")).toBeTruthy();
  expect(document.activeElement).toBe(filter);
});

it("finds the first older unread message without moving an existing selection", () => {
  const load = vi.fn();
  const view = (messages: InboxMessage[]) => (
    <InboxWorkbench workers={[worker]} tasks={[]} connected fallbackRef={{ current: null }}
      onOpenTask={vi.fn()} onClose={vi.fn()}
      inbox={{ messages, hasUnread: true, olderMatch: true, loading: false, marker: null, error: null, load, hasMore: true, toggleRead: vi.fn() }} />
  );
  const { rerender } = render(view([second]));
  fireEvent.click(screen.getByRole("button", { name: "Shared Unread" }));
  expect(load).toHaveBeenCalledWith(true, true);
  rerender(view([second, first]));
  expect(messageButtons()[0].getAttribute("aria-label")).toContain("linked-task");
  expect(load).toHaveBeenCalledTimes(1);
});

it("continues paging when Pending is the initial view but the decision is older", () => {
  const load = vi.fn();
  render(<InboxWorkbench workers={[worker]} tasks={[]} connected pendingFirst fallbackRef={{ current: null }}
    onOpenTask={vi.fn()} onClose={vi.fn()}
    inbox={{ messages: [first], hasUnread: true, hasPendingDecisions: true, olderMatch: false, loading: false, marker: null,
      error: null, load, hasMore: true, toggleRead: vi.fn() }} />);
  expect(screen.getByRole("button", { name: "Pending Decisions" }).getAttribute("aria-pressed")).toBe("true");
  expect(load).toHaveBeenCalledWith(true, false);
  expect(screen.getByText("Finding messages…")).toBeTruthy();
});

it("scopes choice shortcuts to an actionable decision and keeps the custom draft", () => {
  const message = { ...first, decision: { choices: [{ id: "a", label: "Alpha" }, { id: "b", label: "Beta" }] } };
  const answerMessage = vi.fn().mockResolvedValue(false);
  const view = (connected: boolean) => <InboxWorkbench workers={[worker]} tasks={[]} connected={connected}
    fallbackRef={{ current: null }} onOpenTask={vi.fn()} onClose={vi.fn()}
    inbox={{ messages: [message], hasUnread: true, olderMatch: false, loading: false, marker: null, error: null,
      load: vi.fn(), hasMore: false, toggleRead: vi.fn(), answerMessage }} />;
  const { rerender } = render(view(true));
  const panel = screen.getByRole("dialog");
  fireEvent.click(messageButtons()[0]);
  const [a, b] = screen.getAllByRole("radio") as HTMLInputElement[];
  fireEvent.keyDown(panel, { key: "2", isComposing: true });
  expect(b.checked).toBe(false);
  fireEvent.keyDown(panel, { key: "2" });
  expect(b.checked).toBe(true);
  expect(answerMessage).not.toHaveBeenCalled();
  fireEvent.keyDown(b, { key: "Enter", metaKey: true });
  expect(answerMessage).not.toHaveBeenCalled();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Go back" }));
  fireEvent.click(document.activeElement!);
  expect(document.activeElement).toBe(screen.getByRole("radio", { name: "Beta" }));
  expect((screen.getByRole("radio", { name: "Beta" }) as HTMLInputElement).checked).toBe(true);
  fireEvent.click(screen.getByText("Write a custom reply"));
  const text = screen.getByRole("textbox");
  fireEvent.change(text, { target: { value: "Draft" } });
  fireEvent.keyDown(text, { key: "1" });
  expect(a.checked).toBe(false);
  act(() => text.focus());
  fireEvent.keyDown(text, { key: "Enter", ctrlKey: true });
  fireEvent.click(screen.getByRole("button", { name: "Go back" }));
  expect(document.activeElement).toBe(screen.getByRole("textbox"));
  fireEvent.click(screen.getByRole("radio", { name: "Alpha" }));
  fireEvent.click(screen.getByText("Resume custom reply"));
  const resumed = screen.getByRole<HTMLTextAreaElement>("textbox");
  expect(resumed.value).toBe("Draft");
  act(() => resumed.focus());
  rerender(view(false));
  expect(resumed.readOnly).toBe(true);
  expect(document.activeElement).toBe(resumed);
  fireEvent.keyDown(panel, { key: "1" });
  fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter", metaKey: true });
  expect(a.checked).toBe(false);
  expect(answerMessage).not.toHaveBeenCalled();
});

const pending = { ...first, id: "pending", markdown: "[decision-needed] Choose a branch",
  decision: { choices: [{ id: "private-id", label: "Main" }, { id: "release", label: "Release" }] } };

function queue(messages: InboxMessage[], options: { focusTaskId?: string; focusMessageId?: string; hasMore?: boolean } = {}) {
  const { focusTaskId, focusMessageId, hasMore = false } = options;
  const answerMessage = vi.fn().mockResolvedValue(true);
  const load = vi.fn();
  const app = (messages: InboxMessage[]) => <InboxWorkbench workers={[worker]} tasks={[]} connected
    focusTaskId={focusTaskId} focusMessageId={focusMessageId} fallbackRef={{ current: null }}
    onOpenTask={vi.fn()} onClose={vi.fn()} inbox={{ messages, hasUnread: true, olderMatch: false,
      loading: false, hasMore, load, marker: null, error: null, toggleRead: vi.fn(), answerMessage,
      summaryByTask: new Map([[first.taskId, { taskId: first.taskId, pendingDecisionCount: 1, unreadNoticeCount: 0 }]]) }} />;
  const result = render(app(messages), { wrapper: TaskClockProvider });
  return { answerMessage, load, update: (next: InboxMessage[]) => result.rerender(app(next)) };
}

it("keeps pending decisions visible without exposing writes in read-only sessions", () => {
  const answerMessage = vi.fn();
  render(<InboxWorkbench workers={[worker]} tasks={[]} connected readOnly
    fallbackRef={{ current: null }} onOpenTask={vi.fn()} onClose={vi.fn()}
    inbox={{ messages: [pending], hasUnread: true, olderMatch: false, loading: false, marker: null,
      error: null, load: vi.fn(), hasMore: false, toggleRead: vi.fn(), answerMessage }} />);
  expect(screen.getByText(/read-only session/)).toBeTruthy();
  expect(screen.queryByRole("form")).toBeNull();
  expect(screen.queryByRole("button", { name: /Mark read/ })).toBeNull();
  fireEvent.keyDown(messageButtons()[0], { key: "Enter", ctrlKey: true });
  expect(answerMessage).not.toHaveBeenCalled();
});

it("reviews the exact choice before confirming and keeps a failed answer available for retry", () => {
  const { answerMessage } = queue([pending]);
  answerMessage.mockResolvedValueOnce(false);
  fireEvent.click(screen.getByRole("radio", { name: "Main" }));
  fireEvent.click(screen.getByRole("button", { name: "Review" }));
  const review = screen.getByRole("region", { name: "Review answer" });
  expect(review.textContent).toContain("#linked-task");
  expect(within(review).getByText("Main")).toBeTruthy();
  expect(within(review).getByText("private-id")).toBeTruthy();
  expect(document.activeElement).toBe(within(review).getByRole("button", { name: "Go back" }));
  fireEvent.keyDown(document.activeElement!, { key: "Enter", ctrlKey: true });
  expect(answerMessage).not.toHaveBeenCalled();
  fireEvent.click(within(review).getByText("Confirm"));
  expect(answerMessage).toHaveBeenCalledWith(pending, { choiceId: "private-id" });
  fireEvent.click(within(review).getByText("Confirm"));
  expect(answerMessage).toHaveBeenCalledTimes(2);
});

it("only counts structured actionable requests and keeps notices readable without opening them", () => {
  queue([{ ...first, markdown: "[decision] FYI only" }, { ...second, markdown: "Line one\n\nLine two\n\nLine three\n\nLine four" },
    { ...pending, id: "withdrawn", withdrawnAtMs: 1234 }, pending]);
  expect(messageButtons()[0].getAttribute("aria-label")).toContain("Choose a branch");
  expect(messageButtons()[0].textContent).not.toContain("decision-needed");
  expect(messageButtons()[2].getAttribute("aria-label")).toContain("Line four");
  expect(screen.getByRole("form")).toBeTruthy();
  const filter = screen.getByRole("button", { name: "Pending Decisions" });
  expect(filter.textContent).toContain("1");
  fireEvent.click(filter);
  expect(messageButtons()).toHaveLength(1);
  fireEvent.click(messageButtons()[0]);
  expect(screen.queryByText("private-id")).toBeNull();
  expect(screen.queryByRole("button", { name: "Withdraw" })).toBeNull();
});

it("targets the requested message and keeps each message's draft isolated", () => {
  const other = { ...pending, id: "p2", markdown: "Second decision", decision: { choices: [] } };
  const { answerMessage } = queue([pending, other], { focusMessageId: other.id });
  const text = screen.getByRole("textbox");
  fireEvent.change(text, { target: { value: "Draft two" } });
  fireEvent.click(messageButtons()[0]);
  expect(screen.getByRole("textbox")).toBe(text);
  expect((screen.getAllByRole("button", { name: "Review" })[0] as HTMLButtonElement).disabled).toBe(true);
  fireEvent.keyDown(messageButtons()[0], { key: "1" });
  fireEvent.keyDown(screen.getByRole("radio", { name: "Main" }), { key: "Enter" });
  expect(answerMessage).not.toHaveBeenCalled();
  fireEvent.click(messageButtons()[1]);
  expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("Draft two");
  fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter", ctrlKey: true });
  expect(answerMessage).not.toHaveBeenCalled();
  expect(screen.getByText("Draft two")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
  expect(answerMessage).toHaveBeenCalledWith(other, { text: "Draft two" });
  fireEvent.click(messageButtons()[0]);
  expect((screen.getByRole("radio", { name: "Main" }) as HTMLInputElement).checked).toBe(true);
  expect(screen.getAllByRole("form")).toHaveLength(1);
});

it("finds an older task decision without opening an unrelated notice", () => {
  const { load, update } = queue([first, second], { focusTaskId: first.taskId, hasMore: true });
  expect(load).toHaveBeenCalledWith(true, false);
  expect(screen.queryByRole("form")).toBeNull();
  update([first, second, pending]);
  expect(screen.getByRole("form", { name: "Decision request" })).toBeTruthy();
  expect(messageButtons()[0].getAttribute("aria-current")).toBe("true");
  expect(messageButtons()).toHaveLength(3);
  const all = screen.getByRole("button", { name: "All tasks" });
  const only = screen.getByRole("button", { name: "Only #d-task" });
  expect(all.getAttribute("aria-pressed")).toBe("true");
  expect(only.getAttribute("aria-pressed")).toBe("false");
  fireEvent.click(only);
  expect(only.getAttribute("aria-pressed")).toBe("true");
  expect(all.getAttribute("aria-pressed")).toBe("false");
  expect(messageButtons()).toHaveLength(2);
  expect(messageButtons()[0].getAttribute("aria-current")).toBe("true");
  fireEvent.click(all);
  expect(all.getAttribute("aria-pressed")).toBe("true");
  expect(only.getAttribute("aria-pressed")).toBe("false");
  expect(messageButtons()).toHaveLength(3);
});

it("keeps an incoming answer visible until deselection and blocks stale submission", () => {
  const { answerMessage, update } = queue([pending]);
  fireEvent.click(screen.getByRole("button", { name: "Pending Decisions" }));
  fireEvent.click(messageButtons()[0]);
  fireEvent.click(screen.getByRole("radio", { name: "Main" }));
  fireEvent.click(screen.getByRole("button", { name: "Review" }));
  update([{ ...pending, answer: { choiceId: "release", answeredAtMs: 2000, answeredBy: { kind: "admin" },
    appendResult: { outcome: "unavailable", taskId: first.taskId, requestId: "reply", operation: "append", startsRound: false } } }]);
  expect(screen.getByText("Append unavailable")).toBeTruthy();
  expect(screen.getByText("Release")).toBeTruthy();
  expect(screen.queryByRole("form")).toBeNull();
  fireEvent.keyDown(screen.getByRole("dialog"), { key: "Enter", metaKey: true });
  expect(answerMessage).not.toHaveBeenCalled();
  fireEvent.click(messageButtons()[0]);
  expect(screen.getByText("No pending decisions")).toBeTruthy();
});

it("renders every supplied choice and supports numeric shortcuts 1-9", () => {
  const choices = Array.from({ length: 16 }, (_, i) => ({ id: `id-${i}`, label: `Choice ${i + 1} ${"x".repeat(225)}` }));
  const { answerMessage } = queue([{ ...pending, decision: { choices } }], { focusMessageId: pending.id });
  const radios = screen.getAllByRole("radio") as HTMLInputElement[];
  expect(radios).toHaveLength(16);
  fireEvent.keyDown(messageButtons()[0], { key: "3" });
  expect(radios[2].checked).toBe(true);
  fireEvent.click(radios[15]);
  expect(radios[15].checked).toBe(true);
  fireEvent.keyDown(radios[15], { key: "Enter", metaKey: true, isComposing: true });
  expect(answerMessage).not.toHaveBeenCalled();
});

it("opens Pending first, previews the expanded task, and exposes the folded state", () => {
  const onPreview = vi.fn();
  render(<InboxWorkbench workers={[worker]} tasks={[]} connected pendingFirst onPreview={onPreview}
    fallbackRef={{ current: null }} onOpenTask={vi.fn()} onClose={vi.fn()}
    inbox={{ messages: [first, pending], hasUnread: true, olderMatch: false, loading: false, marker: null, error: null,
      load: vi.fn(), hasMore: false, toggleRead: vi.fn(), answerMessage: vi.fn() }} />);
  expect(screen.getByRole("button", { name: "Pending Decisions" }).getAttribute("aria-pressed")).toBe("true");
  expect(messageButtons()).toHaveLength(1);
  const minimize = screen.getByRole("button", { name: "Minimize Inbox" });
  expect(minimize.getAttribute("aria-expanded")).toBe("true");
  fireEvent.click(messageButtons()[0]);
  expect(onPreview).toHaveBeenLastCalledWith(pending.taskId);
  fireEvent.click(minimize);
  expect(screen.getByRole("button", { name: "Restore Inbox" }).getAttribute("aria-expanded")).toBe("false");
});

it("ages only loaded pending decisions and keeps the submitted receipt when another question is pending", async () => {
  const now = Date.now();
  const older = { ...pending, readAtMs: now, createdAtMs: now - 24 * 60_000 - 30_000 };
  const other = { ...pending, id: "other", createdAtMs: now - 70_000, markdown: "Another question" };
  const { update } = queue([other, older, first, { ...pending, id: "withdrawn", withdrawnAtMs: 5 }], { hasMore: true });
  fireEvent.click(screen.getByRole("button", { name: "Pending Decisions" }));
  expect(screen.getByText("Oldest loaded · 24m")).toBeTruthy();
  const request = within(screen.getAllByRole("form")[1]);
  fireEvent.click(request.getByRole("radio", { name: "Main" }));
  fireEvent.click(request.getByRole("button", { name: "Review" }));
  fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
  expect(document.activeElement).toBe(screen.getByRole("region", { name: "Review answer" }));
  update([other, { ...older, answer: { choiceId: "private-id", answeredAtMs: now, answeredBy: { kind: "admin" },
    appendResult: { outcome: "accepted", taskId: first.taskId, requestId: "reply-a", operation: "append", startsRound: true, roundNumber: 4 } } }]);
  const receipt = within(screen.getByRole("region", { name: "Recorded answer" }));
  expect(document.activeElement).toBe(screen.getByRole("region", { name: "Recorded answer" }));
  expect(receipt.getByText("Append accepted")).toBeTruthy();
  expect(receipt.getByText("Starts round").nextElementSibling?.textContent).toBe("Yes");
  expect(receipt.getByText("Round").nextElementSibling?.textContent).toBe("4");
  expect(receipt.getByText("reply-a")).toBeTruthy();
  expect(screen.getByText("Oldest loaded · 1m")).toBeTruthy();
});

it("keeps a shared marker focused while busy and exposes a local retry on failure", () => {
  const toggleRead = vi.fn();
  const attempt = { id: first.id, read: true, key: "one" };
  const view = (marker: (typeof attempt & { error?: string }) | null) => (
    <InboxWorkbench workers={[worker]} tasks={[]} connected fallbackRef={{ current: null }}
      onOpenTask={vi.fn()} onClose={vi.fn()} inbox={{ messages: [first], hasUnread: true, olderMatch: false,
        loading: false, marker, error: null, load: vi.fn(), hasMore: false, toggleRead }} />
  );
  const { rerender } = render(view(null));
  const quick = screen.getByRole("button", { name: "Mark read for all" });
  quick.focus();
  rerender(view(attempt));
  expect(document.activeElement).toBe(quick);
  expect(quick.getAttribute("aria-busy")).toBe("true");
  expect(quick.textContent).toBe("Updating shared status…");
  fireEvent.click(quick);
  expect(toggleRead).not.toHaveBeenCalled();
  rerender(view({ ...attempt, error: "Could not update" }));
  expect(screen.getByRole("alert").textContent).toContain("Could not update");
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  expect(toggleRead).toHaveBeenCalledWith(first);
});

it("returns focus to Unread when a quick read removes the last match", () => {
  const { update } = open();
  const filter = screen.getByRole("button", { name: "Shared Unread" });
  fireEvent.click(filter);
  const quick = screen.getByRole("button", { name: "Mark read for all" });
  quick.focus();
  fireEvent.click(quick);
  update([{ ...first, readAtMs: 4 }, second]);
  expect(document.activeElement).toBe(filter);
  expect(filter.textContent).toContain("0");
});

it("reserves empty artwork for a confirmed page and keeps older-page recovery on failure", () => {
  const load = vi.fn();
  const view = (ready: boolean, loading: boolean, error: "refresh" | "more" | null, connected = true) => (
    <InboxWorkbench workers={[]} tasks={[]} connected={connected} fallbackRef={{ current: null }}
      onOpenTask={vi.fn()} onClose={vi.fn()} inbox={{ ready, loading, error, load, messages: error === "more" ? [first] : [],
        hasMore: error === "more", marker: null, hasUnread: false, olderMatch: false, toggleRead: vi.fn() }} />
  );
  const { rerender } = render(view(false, false, null));
  const art = () => document.querySelector('.inbox-empty svg[aria-hidden="true"]');
  expect(art()).toBeNull();
  rerender(view(true, true, null));
  expect(art()).toBeNull();
  rerender(view(true, false, null, false));
  expect(art()).toBeNull();
  rerender(view(true, false, "refresh"));
  expect(art()).toBeNull();
  expect(screen.getByRole("alert")).toBeTruthy();
  rerender(view(true, false, null));
  expect(art()?.querySelectorAll("path[d]")).toHaveLength(2);
  expect(screen.getAllByRole("status")).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "Refresh Inbox" }));
  expect(load).toHaveBeenCalledWith();
  rerender(view(true, false, "more"));
  fireEvent.click(screen.getByRole("button", { name: "History" }));
  expect(art()).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  expect(load).toHaveBeenLastCalledWith(true);
});

it("keeps History scoped, cancels an inert exit on reversal and skips keyboard and reduced motion", () => {
  let reduce = false;
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes(reduce ? ": reduce" : "no-preference") }));
  try {
    const { toggleRead } = open(true);
    const history = screen.getByRole("button", { name: "History" });
    const all = screen.getByRole("button", { name: "All" });
    const line = document.querySelector(".inbox-triage .selection-line");
    fireEvent.click(history, { detail: 1 });
    expect(screen.getByRole("status").textContent).toContain("No answered or withdrawn decisions");
    expect(document.querySelectorAll('.inbox-empty svg[aria-hidden="true"] path[d]')).toHaveLength(1);
    expect(screen.getByRole("status").textContent).toContain("Loaded messages only");
    expect(document.querySelector('.filter-exit[inert][aria-hidden="true"] .inbox-row')).toBeTruthy();
    expect(screen.getByRole("button", { name: "Load older messages" }).closest("[inert]")).toBeNull();
    fireEvent.click(all, { detail: 1 });
    expect(document.querySelector(".filter-exit, .filter-enter")).toBeNull();
    expect(messageButtons()).toHaveLength(2);
    fireEvent.click(history);
    expect(document.querySelector(".filter-exit, .filter-enter")).toBeNull();
    expect(line?.hasAttribute("data-slide")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Show all messages" }));
    expect(document.activeElement).toBe(all);
    reduce = true;
    fireEvent.click(history, { detail: 1 });
    expect(document.querySelector(".filter-exit, .filter-enter")).toBeNull();
    expect(document.querySelector(".inbox-triage .selection-line")).toBe(line);
    expect(toggleRead).not.toHaveBeenCalled();
  } finally { vi.unstubAllGlobals(); }
});
