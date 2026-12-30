import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import { deferred } from "../../test/fixtures";
import { DocumentsModal } from "./DocumentsModal";

afterEach(cleanup);

it("cancels the conflict comparison on discard and keeps keyboard actions inside the editor", async () => {
  const doc = { id: "hub:memory", spaceId: null, markdown: "Old", revision: 1, updatedBy: null, updatedAtMs: null };
  const stale = deferred<typeof doc>();
  const getDocument = vi.fn().mockResolvedValueOnce(doc).mockReturnValueOnce(stale.promise);
  const putDocument = vi.fn().mockRejectedValue(new HubApiError(409, "Conflict", "Changed"));
  const onClose = vi.fn();
  render(<DocumentsModal clientRef={{ current: { getDocument, putDocument } as unknown as HubClient }}
    workers={[]} canManage onCopyText={vi.fn()} onClose={onClose} />);
  fireEvent.click(await screen.findByText("Edit"));
  const editor = screen.getByRole("textbox");
  fireEvent.change(editor, { target: { value: "Draft" } });
  fireEvent.keyDown(editor, { key: "s", metaKey: true, isComposing: true });
  expect(putDocument).not.toHaveBeenCalled();
  fireEvent.keyDown(editor, { key: "s", metaKey: true });
  await screen.findByText(/Revision conflict/);
  fireEvent.click(screen.getByText("Cancel"));
  const keep = screen.getByRole("button", { name: "Keep editing" });
  expect(document.activeElement).toBe(keep);
  fireEvent.keyDown(keep, { key: "Escape" });
  expect(screen.queryByText("Keep editing")).toBeNull();
  expect(onClose).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("Cancel"));
  fireEvent.click(screen.getByText("Discard"));
  expect(getDocument.mock.calls[1][1].aborted).toBe(true);
  await act(async () => stale.resolve({ ...doc, revision: 2 }));
  expect(screen.queryByLabelText(/Conflict diff/)).toBeNull();
});

it("releases the revision request on returning to the reader", async () => {
  const doc = { id: "hub:memory", spaceId: null, markdown: "Current", revision: 2, updatedBy: null, updatedAtMs: null };
  const stale = deferred<{ revisions: [] }>();
  const listDocumentRevisions = vi.fn().mockReturnValue(stale.promise);
  const client = { getDocument: vi.fn().mockResolvedValue(doc), listDocumentRevisions } as unknown as HubClient;
  render(<DocumentsModal clientRef={{ current: client }} workers={[]} canManage={false} onCopyText={vi.fn()} onClose={vi.fn()} />);
  const button = await screen.findByLabelText("Revisions");
  fireEvent.click(button);
  expect(screen.getByText("Loading revisions…")).toBeTruthy();
  fireEvent.click(button);
  expect(listDocumentRevisions.mock.calls[0][2].aborted).toBe(true);
  await act(async () => stale.reject(new Error("late history")));
  expect(screen.queryByText("late history")).toBeNull();
  expect(await screen.findByText("Current")).toBeTruthy();
});

it("returns focus to the draft after a failed save and to the reader after reload", async () => {
  const doc = { id: "hub:memory", markdown: "Old", revision: 1, updatedBy: null, updatedAtMs: null };
  const save = deferred<never>();
  const getDocument = vi.fn().mockResolvedValueOnce(doc).mockResolvedValue({ ...doc, markdown: "Latest", revision: 2 });
  const putDocument = vi.fn(() => save.promise);
  const client = { getDocument, putDocument } as unknown as HubClient;
  render(<DocumentsModal clientRef={{ current: client }} workers={[]} canManage onCopyText={vi.fn()} onClose={vi.fn()} />);
  fireEvent.click(await screen.findByText("Edit"));
  const editor = screen.getByRole<HTMLTextAreaElement>("textbox");
  fireEvent.change(editor, { target: { value: "Draft" } });
  editor.setSelectionRange(2, 4);
  // Simulate losing focus to the disabled Save button during the request.
  editor.blur();
  fireEvent.click(screen.getByText("Save rev 2"));
  expect(editor.readOnly).toBe(true);
  fireEvent.keyDown(editor, { key: "s", metaKey: true });
  expect(putDocument).toHaveBeenCalledOnce();
  expect(document.activeElement).toBe(document.body);
  await act(async () => save.reject(new HubApiError(409, "Conflict", "Changed", { revision: 2 })));
  expect(screen.getByLabelText("Conflict diff against Hub rev 2")).toBeTruthy();
  expect(editor.readOnly).toBe(false);
  expect(document.activeElement).toBe(editor);
  expect([editor.value, editor.selectionStart, editor.selectionEnd]).toEqual(["Draft", 2, 4]);
  fireEvent.click(screen.getByText("Discard & reload"));
  await screen.findByText("Latest");
  expect(document.activeElement).toBe(screen.getByLabelText("hub:memory content"));
});

function renderBoard(markdown: string) {
  const getDocument = vi.fn(async (id: string) => ({
    id, markdown: id.endsWith(":board") ? markdown : "Memory text", revision: 2, updatedBy: null, updatedAtMs: null,
  }));
  const listDocumentRevisions = vi.fn().mockResolvedValue({ revisions: [] });
  const client = { getDocument, listDocumentRevisions } as unknown as HubClient;
  const onClose = vi.fn();
  const onCopyText = vi.fn();
  render(<DocumentsModal clientRef={{ current: client }} spaceId="team" workers={[]} canManage
    onCopyText={onCopyText} onClose={onClose} />);
  return { onClose, onCopyText, listDocumentRevisions };
}

it("opens a page, remembers each document and has a single close action", async () => {
  const { onClose } = renderBoard("Board text");
  const page = screen.getByRole("region", { name: "Board & Memory" });
  expect(page.classList.contains("workspace-page")).toBe(true);
  await screen.findByText("Board text");
  const board = screen.getByLabelText("space:team:board content");
  fireEvent.scroll(board, { target: { scrollTop: 240 } });
  fireEvent.click(screen.getByText("Memory"));
  await screen.findByText("Memory text");
  const memory = screen.getByLabelText("space:team:memory content");
  expect(memory.scrollTop).toBe(0);
  fireEvent.scroll(memory, { target: { scrollTop: 42 } });
  fireEvent.click(screen.getByText("Board"));
  await screen.findByText("Board text");
  expect(screen.getByLabelText("space:team:board content").scrollTop).toBe(240);
  expect(screen.queryByRole("button", { name: "Back" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Close workbench" }));
  expect(onClose).toHaveBeenCalledOnce();
});

it("protects an unsaved draft on both close and Escape", async () => {
  const { onClose } = renderBoard("Board text");
  fireEvent.click(await screen.findByText("Edit"));
  const editor = screen.getByRole<HTMLTextAreaElement>("textbox");
  fireEvent.change(editor, { target: { value: "Draft" } });
  fireEvent.click(screen.getByRole("button", { name: "Close workbench" }));
  fireEvent.click(await screen.findByRole("button", { name: "Keep editing" }));
  expect(editor.value).toBe("Draft");
  fireEvent.keyDown(editor, { key: "Escape" });
  const discard = await screen.findByRole("button", { name: "Discard & close" });
  expect(onClose).not.toHaveBeenCalled();
  fireEvent.click(discard);
  expect(onClose).toHaveBeenCalledOnce();
});

it("keeps the history shortcut reachable when it replaces the focused reader", async () => {
  renderBoard("Board text");
  await screen.findByText("Board text");
  const reader = screen.getByLabelText("space:team:board content");
  reader.focus();
  fireEvent.keyDown(reader, { key: "h" });
  await screen.findByText("No prior revisions.");
  expect(document.activeElement).toBe(screen.getByLabelText("Revisions"));
  fireEvent.keyDown(document.activeElement!, { key: "h" });
  expect(await screen.findByText("Board text")).toBeTruthy();
});

it("tracks the visible section, including jumps sharing the same bottom scroll position", async () => {
  const markdown = "# Board\n\n## Work\n\n### Review\n\n## Final";
  renderBoard(markdown);
  const reader = await screen.findByLabelText("space:team:board content");
  const headings = await screen.findAllByRole("heading");
  const current = () => screen.getByRole("navigation", { name: "On this page" })
    .querySelector('[aria-current="location"]')?.textContent;
  Object.defineProperties(reader, { clientHeight: { value: 300 }, scrollHeight: { value: 800 } });
  reader.getBoundingClientRect = () => new DOMRect(0, 0, 800, 300);
  headings.forEach((heading, i) => {
    heading.getBoundingClientRect = () => new DOMRect(0, [20, 400, 620, 740][i] - reader.scrollTop, 100, 24);
    heading.scrollIntoView = vi.fn();
  });
  fireEvent.scroll(reader, { target: { scrollTop: 400 } });
  expect(current()).toBe("Work");
  fireEvent.scroll(reader, { target: { scrollTop: 500 } });
  expect(current()).toBe("Final");
  const review = screen.getByRole("button", { name: "Review" });
  fireEvent.click(review);
  expect(document.activeElement).toBe(headings[2]);
  expect(current()).toBe("Review");
  fireEvent.scroll(reader, { target: { scrollTop: 400 } });
  expect(current()).toBe("Work");
  fireEvent.scroll(reader, { target: { scrollTop: 500 } });
  expect(current()).toBe("Final");
  review.focus();
  fireEvent.click(review);
  fireEvent.keyDown(headings[2], { key: "e" });
  expect(screen.getByRole<HTMLTextAreaElement>("textbox").selectionStart).toBe(markdown.indexOf("### Review"));
  fireEvent.click(screen.getByText("Cancel"));
  await screen.findByRole("heading", { name: "Review" });
  expect(current()).toBe("Review");
});

it("anchors edit to the selected source heading and keeps the selection across preview", async () => {
  const markdown = "# Title\n\n~~~md\n## Same\n~~~\n\n## Same\n\n## **Same**\nBody";
  const { listDocumentRevisions } = renderBoard(markdown);
  const page = screen.getByRole("region", { name: "Board & Memory" });
  const headings = await screen.findAllByRole("heading", { name: "Same" });
  fireEvent.click(headings[1]);
  let caretOnFocus: number | undefined;
  page.addEventListener("focusin", event => { caretOnFocus = (event.target as HTMLTextAreaElement).selectionStart; }, { once: true });
  fireEvent.keyDown(page, { key: "e" });
  const editor = screen.getByRole<HTMLTextAreaElement>("textbox");
  expect(document.activeElement).toBe(editor);
  expect(caretOnFocus).toBe(markdown.lastIndexOf("##"));
  expect(editor.selectionStart).toBe(markdown.lastIndexOf("##"));
  fireEvent.keyDown(editor, { key: "h" });
  expect(listDocumentRevisions).not.toHaveBeenCalled();
  editor.setSelectionRange(2, 7);
  fireEvent.click(screen.getByText("Preview"));
  fireEvent.click(screen.getByText("Write"));
  const restored = screen.getByRole<HTMLTextAreaElement>("textbox");
  expect([restored.selectionStart, restored.selectionEnd]).toEqual([2, 7]);
  fireEvent.click(screen.getByText("Cancel"));
  fireEvent.keyDown(page, { key: "h" });
  expect(await screen.findByText("No prior revisions.")).toBeTruthy();
});

it("offers language and copy for code and labelled cards only for regular wide tables", async () => {
  const { onCopyText } = renderBoard("~~~ts\nconst answer = 42;\n~~~\n\nA|B|C|D\n-|-|-|-\n1|2|3|4");
  await screen.findByText("ts");
  fireEvent.click(screen.getByLabelText("Copy code"));
  expect(onCopyText).toHaveBeenCalledWith("code", "const answer = 42;");
  expect(screen.getByText("4").closest("td")?.dataset.column).toBe("D");
  fireEvent.click(screen.getByText("Show table"));
  expect(screen.getByText("Show cards").parentElement?.dataset.grid).toBe("true");
});
