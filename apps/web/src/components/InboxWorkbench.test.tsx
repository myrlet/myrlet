import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { InboxMessage } from "../api/types";
import { makeSnapshot, makeWorker } from "../test/fixtures";
import { InboxWorkbench } from "./InboxWorkbench";

afterEach(cleanup);
const worker = makeWorker("studio", { name: "Studio" });
const first: InboxMessage = {
  id: "one", senderWorkerId: worker.workerId, taskId: "linked-task", createdAtMs: 1000, readAtMs: null, markdown: "# Handoff\n\nReview [notes](https://example.org) and ![chart](https://example.org/image)",
};
const second = { ...first, id: "two", taskId: null, markdown: "Independent message", readAtMs: 2500 };

function open(hasMore = false) {
  const toggleRead = vi.fn();
  const onOpenTask = vi.fn();
  const view = (messages: InboxMessage[], connected = true) => (
    <InboxWorkbench workers={[worker]} tasks={[makeSnapshot("linked-task", { title: "Release notes" })]}
      connected={connected} fallbackRef={{ current: null }} onOpenTask={onOpenTask} onClose={vi.fn()}
      inbox={{ messages, loading: false, marker: null, error: null, load: vi.fn(), hasMore, toggleRead }} />
  );
  const { rerender } = render(view([first, second]));
  return { toggleRead, onOpenTask, update: (messages: InboxMessage[], connected = true) => rerender(view(messages, connected)) };
}

it("reads safe Markdown without changing the marker and only follows an explicit task", async () => {
  const { toggleRead, onOpenTask } = open();
  const article = screen.getByRole("article");
  const link = await within(article).findByRole("link", { name: /notes/ });
  expect(link.getAttribute("rel")).toContain("noreferrer");
  expect(article.querySelector("img")).toBeNull();
  expect(toggleRead).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Open task Release notes" }));
  expect(onOpenTask).toHaveBeenCalledWith(first.taskId);
  fireEvent.click(screen.getByRole("button", { name: "Mark as read" }));
  expect(toggleRead).toHaveBeenCalledWith(first);
  fireEvent.click(screen.getByRole("button", { name: /Independent message/ }));
  expect(screen.queryByRole("button", { name: /Open task/ })).toBeNull();
  expect(screen.getByRole("button", { name: "Mark as unread" })).toBeTruthy();
});

it("retains the selected message, scroll and keyboard target through an insertion", async () => {
  const { update, toggleRead } = open();
  await screen.findByRole("heading", { name: "Handoff" });
  const rows = within(screen.getByRole("navigation", { name: "Messages" })).getAllByRole("button");
  act(() => rows[0].focus());
  fireEvent.keyDown(rows[0], { key: "ArrowDown" });
  expect(document.activeElement).toBe(rows[1]);
  const content = screen.getByRole("region", { name: "Message content" });
  content.scrollTop = 320;
  update([{ ...first, id: "new" }, first, second], false);
  expect(screen.getByRole("region", { name: "Message content" })).toBe(content);
  expect(content.scrollTop).toBe(320);
  expect(document.activeElement).toBe(rows[1]);
  fireEvent.keyDown(content, { key: "ArrowUp" });
  expect(rows[1].getAttribute("aria-current")).toBe("true");
  fireEvent.click(screen.getByRole("button", { name: "Mark as unread" }));
  expect(toggleRead).not.toHaveBeenCalled();
  update([first, { ...second, readAtMs: null }]);
  expect(await within(content).findByText("Independent message")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Mark as read" })).toBeTruthy();
});

it("keeps one message in the tab order and supports unmodified Home and End", () => {
  open();
  const [a, b] = within(screen.getByRole("navigation", { name: "Messages" })).getAllByRole("button");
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
  fireEvent.click(screen.getByRole("button", { name: "Unread" }));
  const list = within(screen.getByRole("navigation", { name: "Messages" }));
  expect(list.getAllByRole("button")).toHaveLength(1);
  const content = screen.getByRole("region", { name: "Message content" });
  content.scrollTop = 280;
  update([{ ...first, readAtMs: 4 }, { ...second, readAtMs: null }]);
  expect(list.getAllByRole("button")).toHaveLength(2);
  expect(screen.getByRole("region", { name: "Message content" })).toBe(content);
  expect(content.scrollTop).toBe(280);
  fireEvent.click(list.getByRole("button", { name: /Independent message/ }));
  expect(list.getAllByRole("button")).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "Unread" }));
  expect(list.getAllByRole("button")).toHaveLength(2);
  expect(list.getByRole("button", { name: /Independent message/ }).getAttribute("aria-current")).toBe("true");
});

it("distinguishes unread filter misses on partial pages from a fully read inbox", () => {
  const { update } = open(true);
  update([second]);
  fireEvent.click(screen.getByRole("button", { name: "Unread" }));
  expect(screen.getByText("No unread messages on loaded pages")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Load older messages" })).toBeTruthy();
  update([second, first]);
  expect(screen.getByRole("button", { name: "Open task Release notes" })).toBeTruthy();
});

it("uses the Worker OS glyph and accessible name in the Inbox", () => {
  const osWorker = makeWorker("linux-worker", {
    name: "Linux box",
    inventory: { slots: 2, capabilities: [], executors: [], osFamily: "linux" },
  });
  const message = { ...first, senderWorkerId: osWorker.workerId, taskId: null };
  render(<InboxWorkbench workers={[osWorker]} tasks={[]} connected fallbackRef={{ current: null }}
    onOpenTask={vi.fn()} onClose={vi.fn()}
    inbox={{ messages: [message], loading: false, marker: null, error: null, load: vi.fn(), hasMore: false, toggleRead: vi.fn() }} />);
  const marks = screen.getAllByRole("img", { name: "Linux operating system" });
  expect(marks.length).toBeGreaterThan(0);
  expect(marks.every(mark => mark.getAttribute("data-os") === "linux")).toBe(true);
});
