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
  const keep = screen.getByText("Keep editing");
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
