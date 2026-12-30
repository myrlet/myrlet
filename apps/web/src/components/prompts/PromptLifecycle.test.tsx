import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { HubClient } from "../../api/client";
import type { PromptRecord } from "../../api/types";
import { SettingsWorkbenchNavContext } from "../../shared/ui/SettingsDialog";
import { deferred } from "../../test/fixtures";
import { PromptsModal } from "./PromptsModal";

afterEach(cleanup);

const record = { id: "hub", name: "myrlet", text: "Original", isDefault: false, createdAtMs: 0, updatedAtMs: 1 };
function setup() {
  const onSelect = vi.fn();
  const hub = {
    listPrompts: vi.fn().mockResolvedValue({ prompts: [{ ...record, byteLength: 8 }] }),
    getPrompt: vi.fn().mockImplementation(async (id: string) => ({ ...record, id, text: id === "hub" ? "Original" : "Workspace" })),
    updatePrompt: vi.fn().mockResolvedValue({ ...record, text: "Saved" }),
  };
  const view = render(<SettingsWorkbenchNavContext.Provider value={{ activeId: "prompts", onSelect,
    items: [{ id: "roles", label: "Roles", icon: null, group: "Spaces & Work" }] }}>
    <PromptsModal clientRef={{ current: hub as unknown as HubClient }} workers={[]}
      spaces={[{ id: "general", name: "General", taskCount: 0 }]} onClose={vi.fn()} onCopyText={vi.fn()} />
  </SettingsWorkbenchNavContext.Provider>);
  return { hub, onSelect, view };
}

it("aborts a manual refresh when changing scope and ignores even a late non-abort failure", async () => {
  const { hub } = setup();
  await screen.findByText("Original");
  const old = deferred<PromptRecord>();
  hub.getPrompt.mockReturnValueOnce(old.promise);
  fireEvent.click(screen.getByLabelText("Refresh Prompts"));
  const signal = hub.getPrompt.mock.lastCall![1];
  fireEvent.click(await screen.findByRole("button", { name: /General · general/ }));
  await screen.findByText("Workspace");
  expect(signal.aborted).toBe(true);
  await act(async () => old.reject(new Error("stale")));
  expect(screen.queryByRole("alert")).toBeNull();
});

it("keeps the draft through IME, Escape on discard, and a settings section change", async () => {
  const { hub, onSelect } = setup();
  fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
  const editor = screen.getByLabelText("Markdown");
  fireEvent.change(editor, { target: { value: "Draft" } });
  fireEvent.keyDown(editor, { key: "Enter", ctrlKey: true, isComposing: true });
  expect(hub.updatePrompt).not.toHaveBeenCalled();
  fireEvent.keyDown(editor, { key: "Escape" });
  const keep = screen.getByRole("button", { name: "Keep editing" });
  expect(document.activeElement).toBe(keep);
  fireEvent.keyDown(keep, { key: "Tab", shiftKey: true });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Discard" }));
  fireEvent.keyDown(document.activeElement!, { key: "Tab" });
  expect(document.activeElement).toBe(keep);
  fireEvent.keyDown(keep, { key: "Escape" });
  expect(document.activeElement).toBe(editor);
  fireEvent.click(screen.getByRole("button", { name: "Roles" }));
  expect(onSelect).not.toHaveBeenCalled();
  const warning = screen.getByRole("alertdialog", { name: "Unsaved Prompt changes" });
  fireEvent.click(within(warning).getByText("Discard & close"));
  expect(onSelect).toHaveBeenCalledWith("roles");
});

it("does not report failed effective reads as an empty chain or refetch the selected scope", async () => {
  const { hub } = setup();
  fireEvent.click(await screen.findByRole("button", { name: /General · general/ }));
  await screen.findByText("Workspace");
  hub.getPrompt.mockRejectedValueOnce(new Error("hub offline"));
  fireEvent.click(screen.getByText("Effective preview"));
  expect((await screen.findByRole("alert")).textContent).toContain("hub offline");
  expect(hub.getPrompt.mock.calls.map(([id]) => id)).toEqual(["hub", "space:general", "hub"]);
});

it("keeps the write receipt when older list and detail reads settle after a save", async () => {
  const { hub } = setup();
  fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
  fireEvent.change(screen.getByLabelText("Markdown"), { target: { value: "Saved" } });
  const stale = deferred<PromptRecord>();
  const list = deferred<{ prompts: [] }>();
  hub.getPrompt.mockReturnValueOnce(stale.promise);
  hub.listPrompts.mockReturnValueOnce(list.promise);
  fireEvent.click(screen.getByLabelText("Refresh Prompts"));
  const detailSignal = hub.getPrompt.mock.lastCall![1];
  const listSignal = hub.listPrompts.mock.lastCall![0];
  fireEvent.click(screen.getByText("Save"));
  await screen.findByText("Saved");
  expect(detailSignal.aborted && listSignal.aborted).toBe(true);
  await act(async () => {
    list.resolve({ prompts: [] });
    stale.resolve(record);
  });
  expect(screen.getByText("Saved")).toBeTruthy();
  expect(screen.getByRole("button", { name: /Hub Configured/ })).toBeTruthy();
});

it("does not replace the open editor's starting text on failed or successful refresh", async () => {
  const { hub } = setup();
  fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
  const editor = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Markdown" });
  hub.getPrompt.mockRejectedValueOnce(new Error("Refresh failed"));
  fireEvent.click(screen.getByLabelText("Refresh Prompts"));
  await screen.findByRole("alert");
  expect(editor.value).toBe("Original");
  expect(screen.getByText("Refresh failed")).toBeTruthy();
  hub.getPrompt.mockResolvedValueOnce({ ...record, text: "Changed remotely" });
  await act(async () => { fireEvent.click(screen.getByLabelText("Refresh Prompts")); });
  expect(editor.value).toBe("Original");
  expect(screen.queryByRole("alert")).toBeNull();
  fireEvent.click(screen.getByText("Cancel"));
  expect(await screen.findByText("Changed remotely")).toBeTruthy();
  expect(hub.updatePrompt).not.toHaveBeenCalled();
});
