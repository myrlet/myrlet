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

it("opens a page, remembers each document and returns via Back", async () => {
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
  fireEvent.click(screen.getByRole("button", { name: "Back" }));
  expect(onClose).toHaveBeenCalledOnce();
});

it("anchors edit to the selected source heading and keeps the selection across preview", async () => {
  const markdown = "# Title\n\n~~~md\n## Same\n~~~\n\n## Same\n\n## **Same**\nBody";
  const { listDocumentRevisions } = renderBoard(markdown);
  const page = screen.getByRole("region", { name: "Board & Memory" });
  const headings = await screen.findAllByRole("heading", { name: "Same" });
  fireEvent.click(headings[1]);
  fireEvent.keyDown(page, { key: "e" });
  const editor = screen.getByRole<HTMLTextAreaElement>("textbox");
  expect(document.activeElement).toBe(editor);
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
