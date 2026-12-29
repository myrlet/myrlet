import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { InboxMessage, InboxPage } from "../api/types";
import { deferred } from "../test/fixtures";
import { useInbox } from "./useInbox";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function message(id: string): InboxMessage {
  return { id, taskId: "task-id", senderWorkerId: "w", markdown: id, createdAtMs: 1, readAtMs: null };
}
function page(ids: string, nextCursor: string | null = null): InboxPage {
  return { messages: ids.split("").map(message), nextCursor };
}
function mount(client: HubClient) {
  const fail = vi.fn();
  return { fail, ...renderHook(({ session, revision }) => useInbox(session, revision, true, fail),
    { initialProps: { session: client as HubClient | null, revision: 0 } }) };
}

const older: InboxMessage = { ...message("old"), decision: { choices: [] } };
const answered: InboxMessage = {
  ...older,
  answer: {
    text: "yes", answeredAtMs: 10, answeredBy: { kind: "admin" },
    appendResult: { taskId: older.taskId, requestId: "reply", operation: "append", outcome: "accepted", startsRound: false },
  },
};

function mountPinned(client: HubClient) {
  const fail = vi.fn();
  vi.spyOn(client, "listInbox").mockResolvedValue(page("a", "older"));
  vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [], nextCursor: null });
  return renderHook((revision: number) => useInbox(client, revision, true, fail, older.id), { initialProps: 0 });
}

it("does not report an empty page as ready while locating a Chat decision or retrying it", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listInbox").mockResolvedValue(page(""));
  vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [], nextCursor: null });
  const retry = deferred<InboxMessage>();
  const read = vi.spyOn(client, "getInboxMessage").mockRejectedValueOnce(new Error("offline")).mockReturnValueOnce(retry.promise);
  const fail = vi.fn();
  const { result } = renderHook(() => useInbox(client, 0, true, fail, older.id));
  await waitFor(() => expect(result.current.error).toBe("refresh"));
  expect(read).toHaveBeenCalledTimes(1);
  await act(async () => result.current.load());
  expect(result.current.ready).toBe(false);
  expect(read).toHaveBeenCalledTimes(2);
  await act(async () => retry.resolve(older));
  expect(result.current.ready).toBe(true);
  expect(result.current.messages).toEqual([older]);
});

it("rereads a pinned decision on Inbox invalidation without dropping it during the read", async () => {
  const client = new HubClient({ baseUrl: "" });
  const refresh = deferred<InboxMessage>();
  const read = vi.spyOn(client, "getInboxMessage").mockResolvedValueOnce(older).mockReturnValueOnce(refresh.promise);
  const { result, rerender } = mountPinned(client);
  await waitFor(() => expect(result.current.messages[0]).toEqual(older));
  rerender(1);
  expect(read).toHaveBeenCalledTimes(2);
  expect(result.current.messages[0]).toEqual(older);
  await act(async () => refresh.resolve(answered));
  expect(result.current.messages[0]).toEqual(answered);
});

it.each(["answer", "withdraw"] as const)("immediately applies a pinned %s and fences stale point reads", async operation => {
  const client = new HubClient({ baseUrl: "" });
  const stale = deferred<InboxMessage>();
  const read = vi.spyOn(client, "getInboxMessage")
    .mockResolvedValueOnce(older).mockReturnValueOnce(stale.promise).mockResolvedValue(older);
  const withdrawn = { ...older, withdrawnAtMs: 20 };
  vi.spyOn(client, "answerInboxMessage").mockResolvedValue(answered);
  vi.spyOn(client, "withdrawInboxMessage").mockResolvedValue(withdrawn);
  const { result, rerender } = mountPinned(client);
  await waitFor(() => expect(result.current.messages[0]).toEqual(older));
  rerender(1);
  await act(async () => {
    const ok = operation === "answer"
      ? await result.current.answerMessage(older, { text: "yes" })
      : await result.current.withdrawMessage(older);
    expect(ok).toBe(true);
  });
  const updated = operation === "answer" ? answered : withdrawn;
  expect(result.current.messages[0]).toEqual(updated);
  expect(read.mock.calls[1][1]?.aborted).toBe(true);
  await act(async () => stale.resolve(older));
  expect(result.current.messages[0]).toEqual(updated);
});

it("never shows a pending form from a list read started before the answer committed", async () => {
  const client = new HubClient({ baseUrl: "" });
  const stale = deferred<InboxPage>();
  const reload = deferred<InboxPage>();
  const original = { messages: [older], nextCursor: null };
  vi.spyOn(client, "listInbox").mockResolvedValueOnce(original).mockReturnValueOnce(stale.promise)
    .mockReturnValueOnce(reload.promise);
  vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [], nextCursor: null });
  vi.spyOn(client, "answerInboxMessage").mockResolvedValue(answered);
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.messages[0]).toEqual(older));
  rerender({ session: client, revision: 1 });
  await act(async () => { await result.current.answerMessage(older, { text: "yes" }); });
  await act(async () => stale.resolve(original));
  expect(result.current.messages[0]).toEqual(answered);
  await act(async () => reload.resolve({ messages: [answered], nextCursor: null }));
  expect(result.current.loading).toBe(false);
});

it("does not report an aborted answer as successful after unmount", async () => {
  const client = new HubClient({ baseUrl: "" });
  const response = deferred<InboxMessage>();
  vi.spyOn(client, "getInboxMessage").mockResolvedValue(older);
  const write = vi.spyOn(client, "answerInboxMessage").mockReturnValue(response.promise);
  const { result, unmount } = mountPinned(client);
  await waitFor(() => expect(result.current.messages[0]).toEqual(older));
  let submitted!: Promise<boolean>;
  act(() => { submitted = result.current.answerMessage(older, { text: "yes" }); });
  unmount();
  expect(write.mock.calls[0][3]?.aborted).toBe(true);
  response.resolve(answered);
  expect(await submitted).toBe(false);
});

it("keeps the last visible message across live insertions and short pages", async () => {
  const client = new HubClient({ baseUrl: "" });
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("ab", "c1"))
    .mockResolvedValueOnce(page("c", "c2")).mockResolvedValueOnce(page("xa", "new"))
    .mockResolvedValueOnce(page("bc", "old")).mockResolvedValueOnce(page("d"));
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(2));
  await act(() => result.current.load(true));
  rerender({ session: client, revision: 1 });
  await waitFor(() => expect(result.current.messages.map(m => m.id).join("")).toBe("xabc"));
  expect(read).toHaveBeenLastCalledWith("new", expect.anything(), 2);
  await act(() => result.current.load(true));
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "c1", null, "new", "old"]);
  expect(result.current.hasMore).toBe(false);
});

it("drops late reads after losing Admin access and fences the next session", async () => {
  const client = new HubClient({ baseUrl: "" });
  const pending = deferred<InboxPage>();
  const read = vi.spyOn(client, "listInbox").mockReturnValueOnce(pending.promise);
  const { result, rerender } = mount(client);
  rerender({ session: null, revision: 1 });
  expect(read.mock.calls[0][1]?.aborted).toBe(true);
  await act(async () => pending.resolve(page("a")));
  expect(result.current.messages).toHaveLength(0);
  expect(read).toHaveBeenCalledTimes(1);
});

it("reuses the write key on retry and reads the authoritative result of a concurrent marker change", async () => {
  const client = new HubClient({ baseUrl: "" });
  const m = message("a");
  vi.spyOn(client, "listInbox").mockResolvedValue(page("a"));
  const write = vi.spyOn(client, "setInboxRead").mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce({ ...m, readAtMs: 2 });
  const { result } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  expect(write).not.toHaveBeenCalled();
  await act(() => result.current.toggleRead(m));
  expect(result.current.marker?.error).toBeTruthy();
  await act(() => result.current.toggleRead(m));
  expect(write.mock.calls[0][2]).toBeTruthy();
  expect(write.mock.calls[1][2]).toBe(write.mock.calls[0][2]);
  expect(result.current.messages[0].readAtMs).toBeNull();
});

it("clears forbidden content and reports an expired session", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("a"))
    .mockRejectedValueOnce(new HubApiError(403, "Forbidden", "Denied"))
    .mockRejectedValueOnce(new HubApiError(401, "Unauthorized", "Expired"));
  const { result, fail } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  await act(() => result.current.load());
  expect(result.current.messages).toHaveLength(0);
  await act(() => result.current.load());
  expect(fail).toHaveBeenCalledWith(client);
});

it("finishes an in-flight continuation before applying a burst of live updates", async () => {
  const client = new HubClient({ baseUrl: "" });
  const pending = deferred<InboxPage>();
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("ab", "cursor"))
    .mockReturnValueOnce(pending.promise)
    .mockResolvedValueOnce(page("xyzab", "after-b")).mockResolvedValueOnce(page("cd", "after-d"));
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(2));
  act(() => { void result.current.load(true); });
  rerender({ session: client, revision: 1 });
  rerender({ session: client, revision: 2 });
  expect(read).toHaveBeenCalledTimes(2);
  await act(async () => pending.resolve(page("cd", "old")));
  await waitFor(() => expect(result.current.loading).toBe(false));
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "cursor", null, "after-b"]);
  expect(result.current.messages.map(m => m.id).join("")).toEqual("xyzabcd");
});

it("stops once a formerly byte-limited page includes the old tail before its last row", async () => {
  const client = new HubClient({ baseUrl: "" });
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("a", "short"))
    .mockResolvedValueOnce(page("bc", "older")).mockResolvedValueOnce(page("abcd", "end"))
    .mockResolvedValueOnce(page("ef"));
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  await act(() => result.current.load(true));
  rerender({ session: client, revision: 1 });
  await waitFor(() => expect(result.current.loading).toBe(false));
  // Keep the complete returned page so its opaque continuation remains valid.
  expect(result.current.messages.map(m => m.id)).toEqual(["a", "b", "c", "d"]);
  expect(read).toHaveBeenCalledTimes(3);
  await act(() => result.current.load(true));
  expect(read.mock.calls[3][0]).toBe("end");
});

it("blocks duplicate writes until the committed marker has been reread", async () => {
  const client = new HubClient({ baseUrl: "" });
  const m = message("a");
  const pending = deferred<InboxPage>();
  vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("a"))
    .mockReturnValueOnce(pending.promise);
  const write = vi.spyOn(client, "setInboxRead").mockResolvedValue({ ...m, readAtMs: 2 });
  const { result } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  await act(() => result.current.toggleRead(m));
  expect(result.current.loading).toBe(true);
  await act(() => result.current.toggleRead(m));
  expect(write).toHaveBeenCalledTimes(1);
  await act(async () => pending.resolve({ messages: [{ ...m, readAtMs: 2 }], nextCursor: null }));
  expect(result.current.messages[0].readAtMs).toBe(2);
});

it("retires a failed marker attempt after another operator changes it", async () => {
  const client = new HubClient({ baseUrl: "" });
  const m = message("a");
  const read = vi.spyOn(client, "listInbox").mockResolvedValue(page("a"));
  const write = vi.spyOn(client, "setInboxRead").mockRejectedValue(new Error("lost receipt"));
  const { result } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  await act(() => result.current.toggleRead(m));
  expect(result.current.marker?.error).toBeTruthy();
  read.mockResolvedValueOnce({ messages: [{ ...m, readAtMs: 2 }], nextCursor: null });
  await act(() => result.current.load());
  await act(() => result.current.load());
  expect(result.current.marker).toBeNull();
  await act(() => result.current.toggleRead(m));
  expect(write.mock.calls[0][2]).not.toBe(write.mock.calls[1][2]);
});

it("discards a stale list response after the read-marker request is forbidden", async () => {
  const client = new HubClient({ baseUrl: "" });
  const pending = deferred<InboxPage>();
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("a"))
    .mockReturnValueOnce(pending.promise);
  vi.spyOn(client, "setInboxRead").mockRejectedValueOnce(new HubApiError(403, "Forbidden", "Denied"));
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  rerender({ session: client, revision: 1 });
  await act(() => result.current.toggleRead(message("a")));
  expect(result.current.messages).toHaveLength(0);
  await act(async () => pending.resolve(page("a")));
  expect(result.current.messages).toHaveLength(0);
  expect(read.mock.calls[1][1]?.aborted).toBe(true);
  expect(result.current.loading).toBe(false);
  expect(result.current.marker).toBeNull();
});

it("checks beyond the loaded page for unread mail and stops at the first match", async () => {
  const client = new HubClient({ baseUrl: "" });
  const first = { messages: [{ ...message("a"), readAtMs: 4 }], nextCursor: "later" };
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(first)
    .mockResolvedValueOnce(page("b", "tail")).mockResolvedValueOnce(first)
    .mockResolvedValueOnce({ messages: [{ ...message("b"), readAtMs: 5 }], nextCursor: null });
  const fail = vi.fn();
  const { result, rerender } = renderHook((revision: number) => useInbox(client, revision, false, fail), { initialProps: 0 });
  await waitFor(() => expect(result.current.hasUnread).toBe(true));
  expect(result.current.messages).toEqual(first.messages);
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "later"]);
  rerender(1);
  await waitFor(() => expect(result.current.hasUnread).toBe(false));
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "later", null, "later"]);
});

it("keeps an older unread marker through a closed refresh and cancels probes on access loss", async () => {
  const client = new HubClient({ baseUrl: "" });
  const first = { messages: [{ ...message("a"), readAtMs: 4 }], nextCursor: "later" };
  const probe = deferred<InboxPage>();
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(first).mockResolvedValueOnce(page("b"))
    .mockResolvedValueOnce(page("b")).mockResolvedValueOnce(first).mockReturnValueOnce(probe.promise);
  const fail = vi.fn();
  const { result, rerender } = renderHook(({ session, revision, open }) => useInbox(session, revision, open, fail),
    { initialProps: { session: client as HubClient | null, revision: 0, open: true } });
  await waitFor(() => expect(result.current.hasUnread).toBe(true));
  await act(() => result.current.load(true));
  rerender({ session: client, revision: 1, open: false });
  await waitFor(() => expect(read).toHaveBeenCalledTimes(5));
  expect(result.current.hasUnread).toBe(true);
  rerender({ session: null, revision: 1, open: false });
  expect(read.mock.calls[4][1]?.aborted).toBe(true);
  expect(result.current.hasUnread).toBe(false);
  await act(async () => probe.resolve(page("late")));
  expect(result.current.hasUnread).toBe(false);
});

it("follows an older unread match without skipping intervening rows or restarting the search", async () => {
  const client = new HubClient({ baseUrl: "" });
  const first = { messages: [{ ...message("a"), readAtMs: 3 }], nextCursor: "b" };
  const middle = { messages: [{ ...message("b"), readAtMs: 2 }], nextCursor: "c" };
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(first)
    .mockResolvedValueOnce(middle).mockResolvedValueOnce(page("c", "d"))
    .mockResolvedValueOnce(middle).mockResolvedValueOnce(page("c", "d"));
  const { result } = mount(client);
  await waitFor(() => expect(result.current.olderMatch).toBe(true));
  await act(() => result.current.load(true, true));
  expect(result.current.messages.map(m => m.id)).toEqual(["a", "b", "c"]);
  expect(result.current.hasMore).toBe(true);
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "b", "c", "b", "c"]);
});

it("keeps read decisions out of unread counts and follows notice-only summary pages", async () => {
  const client = new HubClient({ baseUrl: "" });
  const read = vi.spyOn(client, "listInbox").mockResolvedValue({ messages: [{ ...older, readAtMs: 1 }], nextCursor: "older" });
  const pending = { taskId: older.taskId, pendingDecisionCount: 1, unreadNoticeCount: 0 };
  const summary = vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [pending], nextCursor: null });
  const { result, rerender } = mount(client);
  await waitFor(() => expect(result.current.summaryByTask.size).toBe(1));
  expect(result.current.hasPendingDecisions).toBe(true);
  expect(result.current.hasUnread).toBe(false);
  expect(result.current.olderMatch).toBe(false);
  summary.mockResolvedValueOnce({ tasks: [pending], nextCursor: "next" })
    .mockResolvedValueOnce({ tasks: [{ taskId: "z", pendingDecisionCount: 0, unreadNoticeCount: 1 }], nextCursor: null });
  rerender({ session: client, revision: 1 });
  await waitFor(() => expect(result.current.olderMatch).toBe(true));
  expect(result.current.hasUnread).toBe(true);
  expect(read).toHaveBeenCalledTimes(2);
});

it("includes an unread pinned receipt even when all ordinary rows are read", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "getInboxMessage").mockResolvedValue(answered);
  const { result } = mountPinned(client);
  vi.mocked(client.listInbox).mockResolvedValue({ messages: [{ ...message("a"), readAtMs: 1 }], nextCursor: "older" });
  await waitFor(() => expect(result.current.messages[0]).toEqual(answered));
  await act(() => result.current.load());
  expect(result.current.hasUnread).toBe(true);
});

it("keeps the last good page on a stalled cursor and never restarts at the end", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [], nextCursor: null });
  const read = vi.spyOn(client, "listInbox").mockResolvedValueOnce(page("a", "more"))
    .mockResolvedValueOnce(page("b", "more")).mockResolvedValue(page("b"));
  const { result } = mount(client);
  await waitFor(() => expect(result.current.hasMore).toBe(true));
  await act(() => result.current.load(true));
  expect(result.current.error).toBe("more");
  expect(result.current.messages.map(m => m.id)).toEqual(["a"]);
  await act(() => result.current.load(true));
  await act(() => result.current.load(true));
  expect(read.mock.calls.map(call => call[0])).toEqual([null, "more", "more"]);
  expect(result.current.messages.map(m => m.id)).toEqual(["a", "b"]);
});

it("serializes quick read and answer through reconciliation and releases busy after a failed refresh", async () => {
  const client = new HubClient({ baseUrl: "" });
  const refresh = deferred<InboxPage>();
  vi.spyOn(client, "getInboxSummary").mockResolvedValue({ tasks: [], nextCursor: null });
  vi.spyOn(client, "listInbox").mockResolvedValueOnce({ messages: [older], nextCursor: null })
    .mockReturnValueOnce(refresh.promise).mockResolvedValue({ messages: [answered], nextCursor: null });
  vi.spyOn(client, "setInboxRead").mockResolvedValue({ ...older, readAtMs: 1 });
  const send = vi.spyOn(client, "answerInboxMessage").mockResolvedValue(answered);
  const { result } = mount(client);
  await waitFor(() => expect(result.current.messages).toHaveLength(1));
  await act(() => result.current.toggleRead(older));
  await act(async () => { expect(await result.current.answerMessage(older, { text: "yes" })).toBe(false); });
  expect(send).not.toHaveBeenCalled();
  await act(async () => refresh.reject(new Error("refresh failed")));
  expect(result.current.marker).toBeNull();
  expect(result.current.error).toBe("refresh");
  await act(async () => { expect(await result.current.answerMessage(older, { text: "yes" })).toBe(true); });
  expect(send).toHaveBeenCalledTimes(1);
});

it("does not repopulate summary counts from a read that predates a denial", async () => {
  const client = new HubClient({ baseUrl: "" });
  const counts = deferred<Awaited<ReturnType<HubClient["getInboxSummary"]>>>();
  vi.spyOn(client, "getInboxSummary").mockReturnValue(counts.promise);
  vi.spyOn(client, "listInbox").mockRejectedValue(new HubApiError(403, "Forbidden", "Denied"));
  const { result } = mount(client);
  await waitFor(() => expect(result.current.error).toBe("refresh"));
  await act(async () => counts.resolve({ tasks: [{ taskId: "a", pendingDecisionCount: 1, unreadNoticeCount: 1 }], nextCursor: null }));
  expect(result.current.summaryByTask.size).toBe(0);
  expect(result.current.hasUnread).toBe(false);
  expect(result.current.hasPendingDecisions).toBe(false);
});

it("keeps a failed pinned marker retry key until a point read confirms the change", async () => {
  const client = new HubClient({ baseUrl: "" });
  const point = vi.spyOn(client, "getInboxMessage").mockResolvedValue(older);
  const write = vi.spyOn(client, "setInboxRead").mockRejectedValue(new Error("lost response"));
  const { result, rerender } = mountPinned(client);
  await waitFor(() => expect(result.current.messages[0]).toEqual(older));
  await act(() => result.current.toggleRead(older));
  expect(result.current.marker?.error).toBeTruthy();
  await act(() => result.current.toggleRead(older));
  expect(write.mock.calls[1][2]).toBe(write.mock.calls[0][2]);
  point.mockResolvedValue({ ...older, readAtMs: 4 });
  rerender(1);
  await waitFor(() => expect(result.current.messages[0].readAtMs).toBe(4));
  expect(result.current.marker).toBeNull();
});

it("reuses a decision key only for retries of the same answer", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "getInboxMessage").mockResolvedValue(older);
  const answer = vi.spyOn(client, "answerInboxMessage").mockRejectedValue(new Error("offline"));
  const withdraw = vi.spyOn(client, "withdrawInboxMessage").mockResolvedValue({ ...older, withdrawnAtMs: 20 });
  const { result } = mountPinned(client);
  await waitFor(() => expect(result.current.messages[0]).toEqual(older));

  for (const text of ["yes", "yes", "no"]) {
    await act(async () => {
      expect(await result.current.answerMessage(older, { text })).toBe(false);
    });
  }
  const [first, retry, changed] = answer.mock.calls.map(call => call[2]);
  expect(retry).toBe(first);
  expect(changed).not.toBe(first);
  await act(async () => {
    expect(await result.current.withdrawMessage(older)).toBe(true);
  });
  expect(withdraw.mock.calls[0][1]).not.toBe(changed);
});
