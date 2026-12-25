/**
 * Scoped Prompts modal: one row per scope, Markdown preview, create/edit/delete
 * through the mocked Hub client, byte-size limits, and inline error display.
 */

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubApiError } from "../../api/http";
import type { PromptRecord, PromptSummary, WorkerRecord } from "../../api/types";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { PromptsModal } from "./PromptsModal";

afterEach(cleanup);

const SPACES: readonly TaskSpaceSummary[] = [
  { id: "general", name: "General", taskCount: 0 },
  { id: "homelab", name: "Homelab", taskCount: 2 },
];

const WORKERS: readonly WorkerRecord[] = [
  {
    workerId: "PATNDX9X4DDMN9B4",
    online: true,
    revoked: false,
    approval: "approved",
    permissionTier: "worker",
    draining: false,
    activeTasks: 0,
    name: "Builder",
    inventory: null,
    unknownCapabilities: [],
    lastSeenAtMs: null,
    metrics: { latest: null, freshness: "neverReported" },
  },
];

function summary(
  id: string,
  name: string,
  textLength: number,
  isDefault = false,
): PromptSummary {
  return {
    id,
    name,
    byteLength: textLength,
    isDefault,
    createdAtMs: 10,
    updatedAtMs: 20,
  };
}

function record(
  id: string,
  name: string,
  text: string,
  isDefault = false,
): PromptRecord {
  return { id, name, text, isDefault, createdAtMs: 10, updatedAtMs: 20 };
}

interface MockClient {
  listPrompts: ReturnType<typeof vi.fn>;
  getPrompt: ReturnType<typeof vi.fn>;
  updatePrompt: ReturnType<typeof vi.fn>;
  deletePrompt: ReturnType<typeof vi.fn>;
}

/** Only the Hub Prompt is configured by default; Space/Worker scopes are unset. */
function client(overrides: Partial<MockClient> = {}): MockClient {
  const base: MockClient = {
    listPrompts: vi.fn().mockResolvedValue({
      prompts: [summary("hub", "myrlet", 16, true)],
    }),
    getPrompt: vi.fn().mockImplementation(async (id: string) => {
      if (id === "hub") return record("hub", "myrlet", "# Hub\n\nBe precise.", true);
      throw new HubApiError(404, "NotFound", "not configured");
    }),
    updatePrompt: vi.fn().mockImplementation(async (id: string, request: { text: string }) =>
      record(id, id === "hub" ? "myrlet" : id.slice(id.indexOf(":") + 1), request.text),
    ),
    deletePrompt: vi.fn().mockImplementation(async (id: string) => ({ id, removed: true })),
  };
  return { ...base, ...overrides };
}

interface Deferred<T> {
  readonly promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason?: unknown) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((settle, fail) => {
    resolve = settle;
    reject = fail;
  });
  return { promise, resolve, reject };
}

/** A client backed by a mutable record store, so re-reads see saved Prompts. */
function storeClient(
  initial: readonly PromptRecord[],
  overrides: Partial<MockClient> = {},
): { hub: MockClient; store: Map<string, PromptRecord> } {
  const store = new Map(initial.map((entry) => [entry.id, entry]));
  const hub = client({
    listPrompts: vi.fn().mockImplementation(async () => ({
      prompts: [...store.values()].map((entry) =>
        summary(entry.id, entry.name, new TextEncoder().encode(entry.text).length),
      ),
    })),
    getPrompt: vi.fn().mockImplementation(async (id: string) => {
      const found = store.get(id);
      if (found !== undefined) return found;
      throw new HubApiError(404, "NotFound", "not configured");
    }),
    ...overrides,
  });
  return { hub, store };
}

function renderModal(hub: MockClient, onClose = vi.fn()) {
  render(
    <PromptsModal
      clientRef={{ current: hub as never }}
      spaces={SPACES}
      workers={WORKERS}
      onClose={onClose}
      onCopyText={() => undefined}
    />,
  );
  return { hub, onClose };
}

describe("PromptsModal", () => {
  it("lists one row per scope and previews the Hub Prompt as Markdown", async () => {
    const hub = client();
    renderModal(hub);

    expect(await screen.findByRole("button", { name: /Hub Configured/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /General · general Not set/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Homelab · homelab Not set/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Builder Configured|Builder Not set/ })).toBeTruthy();

    // The Hub Prompt renders through the Markdown reader, not a raw frame.
    expect(await screen.findByRole("heading", { name: "Hub" })).toBeTruthy();
    expect(await screen.findByText("Be precise.")).toBeTruthy();
    expect(screen.getByText("Myrlet default")).toBeTruthy();
    expect(hub.getPrompt).toHaveBeenCalledWith("hub", expect.anything());
  });

  it("lists independent named Prompts in the Named group, previews, and falls back to Hub on delete", async () => {
    const hub = client({
      listPrompts: vi.fn().mockResolvedValue({
        prompts: [
          summary("hub", "myrlet", 16, true),
          summary("review", "review", 22),
        ],
      }),
      getPrompt: vi.fn().mockImplementation(async (id: string) => {
        if (id === "hub") return record("hub", "myrlet", "# Hub\n\nBe precise.", true);
        if (id === "review") return record("review", "review", "# Review\n\nCheck diffs.", false);
        throw new HubApiError(404, "NotFound", "not found");
      }),
      deletePrompt: vi.fn().mockResolvedValue({ id: "review", removed: true }),
    });
    renderModal(hub);

    expect(await screen.findByRole("button", { name: /Hub Configured/ })).toBeTruthy();
    expect(screen.getByText("2", { selector: ".prompts-modal-count" })).toBeTruthy();
    const namedButton = screen.getByRole("button", { name: /review Configured/ });
    fireEvent.click(namedButton);

    expect(await screen.findByText("Check diffs.")).toBeTruthy();
    expect(screen.getByText("Named Prompt")).toBeTruthy();
    expect(screen.getByText("Explicit key")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    const confirmDialog = screen.getByRole("alertdialog", { name: "Confirm Prompt deletion" });
    fireEvent.click(within(confirmDialog).getByRole("button", { name: "Delete" }));

    await waitFor(() => {
      expect(hub.deletePrompt).toHaveBeenCalledWith("review");
      expect(screen.queryByRole("button", { name: /review Configured/ })).toBeNull();
    });
    expect(await screen.findByText("Be precise.")).toBeTruthy();
  });

  it("shows the normal empty state for an unset scope and creates a Prompt", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Homelab · homelab Not set/ }));

    // A 404 detail read is the empty state, not an error.
    expect(await screen.findByText("No Prompt set")).toBeTruthy();
    expect(screen.getByText(/Add project conventions here\./)).toBeTruthy();
    expect(screen.queryByText(/not configured/)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /Builder Not set/ }));
    expect(await screen.findByText(/Describe this Worker’s tools and environment\./)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Homelab · homelab Not set/ }));
    expect(await screen.findByText(/Add project conventions here\./)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Create Prompt" }));
    const editor = screen.getByRole("textbox", { name: "Markdown" });
    fireEvent.change(editor, { target: { value: "# Homelab" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(hub.updatePrompt).toHaveBeenCalledWith("space:homelab", { text: "# Homelab" }),
    );
    // After the save the scope is configured and its text previews.
    expect(await screen.findByRole("heading", { name: "Homelab" })).toBeTruthy();
  });

  it("edits an existing Prompt and PUTs the new text", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const editor = screen.getByRole("textbox", { name: "Markdown" });
    fireEvent.change(editor, { target: { value: "# Hub\n\nUpdated." } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(hub.updatePrompt).toHaveBeenCalledWith("hub", { text: "# Hub\n\nUpdated." }),
    );
    expect(
      await screen.findByText("Customized", { selector: ".prompts-source-badge" }),
    ).toBeTruthy();
  });

  it("deletes a Prompt after a confirmation", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");

    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Confirm Prompt deletion" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));

    await waitFor(() => expect(hub.deletePrompt).toHaveBeenCalledWith("hub"));
    // The scope returns to its empty state.
    expect(await screen.findByText("No Prompt set")).toBeTruthy();
    expect(screen.getByText(/Set shared Myrlet usage and delivery guidance here\./)).toBeTruthy();
  });

  it("surfaces a Hub save error inline and keeps the editor open", async () => {
    const hub = client({
      updatePrompt: vi
        .fn()
        .mockRejectedValue(new HubApiError(400, "InvalidInput", "text must not be blank")),
    });
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "# Broken" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByText(/text must not be blank/)).toBeTruthy();
    // The editor stays open so the operator can fix the text.
    expect(screen.getByRole("textbox", { name: "Markdown" })).toBeTruthy();
  });

  it("blocks a blank Prompt before it reaches the Hub", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "   " },
    });

    expect(screen.getByText("A Prompt cannot be blank.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Save" }).hasAttribute("disabled")).toBe(true);
    expect(hub.updatePrompt).not.toHaveBeenCalled();
  });

  it("shows the UTF-8 byte size and the 64 KiB limit near the editor", async () => {
    const hub = client();
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Hub Configured/ }));
    await screen.findByText("Be precise.");
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    await screen.findByRole("textbox", { name: "Markdown" });

    // The Hub text "# Hub\n\nBe precise." is 18 UTF-8 bytes; the limit is 64 KiB.
    expect(screen.getByText(/18 B \/ 64\.0 KiB/)).toBeTruthy();
  });

  it("shows the space-changed catalog error without ending the surface", async () => {
    const hub = client({
      listPrompts: vi
        .fn()
        .mockRejectedValue(new HubApiError(503, "ServiceUnavailable", "prompts unavailable")),
    });
    renderModal(hub);

    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByText(/prompts unavailable/)).toBeTruthy();
  });

  it("keeps a newer selection when an earlier save resolves late", async () => {
    const put = deferred<PromptRecord>();
    const { hub, store } = storeClient(
      [
        record("hub", "myrlet", "# Hub\n\nBe precise."),
        record("space:general", "general", "# General\n\nGeneral body."),
      ],
      { updatePrompt: vi.fn().mockReturnValue(put.promise) },
    );
    renderModal(hub);

    // A = Homelab (unset): open its editor and start a save.
    fireEvent.click(await screen.findByRole("button", { name: /Homelab · homelab Not set/ }));
    expect(await screen.findByText("No Prompt set")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Create Prompt" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "# Homelab" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(hub.updatePrompt).toHaveBeenCalledWith("space:homelab", { text: "# Homelab" }),
    );

    // B = General: navigate to it and edit it while A's PUT is still pending.
    fireEvent.click(screen.getByRole("button", { name: /General · general Configured/ }));
    expect(await screen.findByText("General body.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(
      (screen.getByRole("textbox", { name: "Markdown" }) as HTMLTextAreaElement).value,
    ).toBe("# General\n\nGeneral body.");
    expect(screen.getByRole("button", { name: "Save" }).hasAttribute("disabled")).toBe(false);

    // A's save resolves late and must not touch B's editor.
    const savedRecord = record("space:homelab", "homelab", "# Homelab\n\nSaved body.");
    store.set("space:homelab", savedRecord);
    await act(async () => {
      put.resolve(savedRecord);
    });

    expect(
      screen
        .getByRole("button", { name: /General · general Configured/ })
        .getAttribute("aria-current"),
    ).toBe("true");
    expect(
      (screen.getByRole("textbox", { name: "Markdown" }) as HTMLTextAreaElement).value,
    ).toBe("# General\n\nGeneral body.");
    expect(screen.queryByDisplayValue(/Homelab/)).toBeNull();
    // The configured map still reflects A's successful save.
    expect(
      await screen.findByRole("button", { name: /Homelab · homelab Configured/ }),
    ).toBeTruthy();

    // B's preview is intact after leaving its editor.
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await screen.findByText("General body.")).toBeTruthy();

    // Returning to A reads its new text.
    fireEvent.click(screen.getByRole("button", { name: /Homelab · homelab Configured/ }));
    expect(await screen.findByText("Saved body.")).toBeTruthy();
  });

  it("does not clear a newer selection when an earlier delete resolves late", async () => {
    const removal = deferred<{ id: string; removed: true }>();
    const { hub, store } = storeClient(
      [
        record("hub", "myrlet", "# Hub\n\nBe precise."),
        record("space:homelab", "homelab", "# Homelab\n\nHomelab body."),
      ],
      { deletePrompt: vi.fn().mockReturnValue(removal.promise) },
    );
    renderModal(hub);

    // The Hub is selected by default and configured.
    expect(await screen.findByText("Be precise.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Confirm Prompt deletion" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(hub.deletePrompt).toHaveBeenCalledWith("hub"));

    // Navigate to another configured scope while DELETE is pending.
    fireEvent.click(screen.getByRole("button", { name: /Homelab · homelab Configured/ }));
    expect(await screen.findByText("Homelab body.")).toBeTruthy();

    store.delete("hub");
    await act(async () => {
      removal.resolve({ id: "hub", removed: true });
    });

    // B still owns the preview; only A's configured state changed.
    expect(
      screen
        .getByRole("button", { name: /Homelab · homelab Configured/ })
        .getAttribute("aria-current"),
    ).toBe("true");
    expect(screen.getByText("Homelab body.")).toBeTruthy();
    expect(screen.queryByText("No Prompt set")).toBeNull();
    expect(await screen.findByRole("button", { name: /Hub Not set/ })).toBeTruthy();
  });

  it("drops a save error that resolves after the operator moved on", async () => {
    const put = deferred<PromptRecord>();
    const { hub } = storeClient(
      [
        record("hub", "myrlet", "# Hub\n\nBe precise."),
        record("space:general", "general", "# General\n\nGeneral body."),
      ],
      { updatePrompt: vi.fn().mockReturnValue(put.promise) },
    );
    renderModal(hub);

    // A = Homelab (unset): start a save.
    fireEvent.click(await screen.findByRole("button", { name: /Homelab · homelab Not set/ }));
    expect(await screen.findByText("No Prompt set")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Create Prompt" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "# Homelab" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(hub.updatePrompt).toHaveBeenCalledWith("space:homelab", { text: "# Homelab" }),
    );

    fireEvent.click(screen.getByRole("button", { name: /General · general Configured/ }));
    expect(await screen.findByText("General body.")).toBeTruthy();

    // A's PUT rejects after B was selected; A's error is dropped, not shown on B.
    await act(async () => {
      put.reject(new HubApiError(400, "InvalidInput", "text must not be blank"));
    });

    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText("General body.")).toBeTruthy();

    // Returning to A restores its retained draft, not B's record or A's stale error.
    fireEvent.click(screen.getByRole("button", { name: /Homelab · homelab Not set/ }));
    const restoredDraft = (await screen.findByRole("textbox", {
      name: "Markdown",
    })) as HTMLTextAreaElement;
    expect(restoredDraft.value).toBe("# Homelab");
    expect(screen.queryByText("No Prompt set")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText(/text must not be blank/)).toBeNull();
  });

  it("guards the failed draft on close and clears it only after retry succeeds", async () => {
    const hub = client();
    hub.updatePrompt.mockRejectedValueOnce(new Error("network failure"));
    const { onClose } = renderModal(hub);
    await screen.findByText("Be precise.");
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "# Draft after failure" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByRole("alert");
    fireEvent.click(screen.getByRole("button", { name: "Close Prompts" }));
    const warning = screen.getByRole("alertdialog", { name: "Unsaved Prompt changes" });
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(within(warning).getByRole("button", { name: "Keep editing" }));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByRole("heading", { name: "Draft after failure" });
    expect(hub.updatePrompt).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByRole("button", { name: "Close Prompts" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("blocks a second write to a scope whose save is pending, then releases it", async () => {
    const put = deferred<PromptRecord>();
    const { hub, store } = storeClient(
      [
        record("hub", "myrlet", "# Hub\n\nBe precise."),
        record("space:general", "general", "# General\n\nGeneral body."),
        record("space:homelab", "homelab", "# Homelab\n\nHomelab body."),
      ],
      { updatePrompt: vi.fn().mockReturnValue(put.promise) },
    );
    renderModal(hub);

    // A = Homelab: edit and start a save.
    fireEvent.click(await screen.findByRole("button", { name: /Homelab · homelab Configured/ }));
    expect(await screen.findByText("Homelab body.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "# Homelab\n\nSaved body." },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(hub.updatePrompt).toHaveBeenCalledTimes(1));

    // Navigation stays open: B, then back to A while A's PUT is still pending.
    fireEvent.click(screen.getByRole("button", { name: /General · general Configured/ }));
    expect(await screen.findByText("General body.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Edit" }).hasAttribute("disabled")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: /Homelab · homelab Configured/ }));
    const editor = await screen.findByRole("textbox", { name: "Markdown" });
    expect((editor as HTMLTextAreaElement).value).toBe("# Homelab\n\nSaved body.");
    expect((editor as HTMLTextAreaElement).readOnly).toBe(true);
    const save = screen.getByRole("button", { name: "Saving…" });
    expect(save.hasAttribute("disabled")).toBe(true);
    fireEvent.click(save);
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
    expect(hub.updatePrompt).toHaveBeenCalledTimes(1);
    expect(hub.deletePrompt).not.toHaveBeenCalled();

    // The pending save completes while A is selected again: A shows the saved text and
    // its actions are released.
    const saved = record("space:homelab", "homelab", "# Homelab\n\nSaved body.");
    store.set("space:homelab", saved);
    await act(async () => {
      put.resolve(saved);
    });

    expect(await screen.findByText("Saved body.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Edit" }).hasAttribute("disabled")).toBe(false);
    expect(screen.getByRole("button", { name: "Delete" }).hasAttribute("disabled")).toBe(false);
    expect(screen.queryByRole("status")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(
      (screen.getByRole("textbox", { name: "Markdown" }) as HTMLTextAreaElement).value,
    ).toBe("# Homelab\n\nSaved body.");
  });

  it("blocks Create on an unset scope while its first save is pending", async () => {
    const put = deferred<PromptRecord>();
    const { hub } = storeClient(
      [
        record("hub", "myrlet", "# Hub\n\nBe precise."),
        record("space:general", "general", "# General\n\nGeneral body."),
      ],
      { updatePrompt: vi.fn().mockReturnValue(put.promise) },
    );
    renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Homelab · homelab Not set/ }));
    expect(await screen.findByText("No Prompt set")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Create Prompt" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "# Homelab" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(hub.updatePrompt).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole("button", { name: /General · general Configured/ }));
    expect(await screen.findByText("General body.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Homelab · homelab Not set/ }));
    const pending = await screen.findByRole("button", { name: "Saving…" });
    expect(pending.hasAttribute("disabled")).toBe(true);
    expect(screen.queryByRole("button", { name: "Create Prompt" })).toBeNull();
    expect(hub.updatePrompt).toHaveBeenCalledTimes(1);

    await act(async () => {
      put.reject(new HubApiError(400, "InvalidInput", "text must not be blank"));
    });
    // The failed write restores the submitted text for a retry in its own scope.
    const editor = await screen.findByRole("textbox", { name: "Markdown" });
    expect((editor as HTMLTextAreaElement).value).toBe("# Homelab");
    expect(screen.getByRole("button", { name: "Save" }).hasAttribute("disabled")).toBe(false);
  });

  it("preserves unsaved drafts across scope switches and focuses Cancel on delete confirm (UX-003, UX-014)", async () => {
    const { hub } = storeClient([
      record("hub", "myrlet", "# Hub\n\nBe precise."),
      record("space:general", "general", "# General\n\nGeneral body."),
    ]);
    renderModal(hub);

    // Switch to unset Homelab, type unsaved text, switch away, and return.
    fireEvent.click(await screen.findByRole("button", { name: /Homelab · homelab Not set/ }));
    expect(await screen.findByText("No Prompt set")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Create Prompt" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "# Draft kept in memory" },
    });

    fireEvent.click(screen.getByRole("button", { name: /General · general Configured/ }));
    expect(await screen.findByText("General body.")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Homelab · homelab Not set · Unsaved/ })).toBeTruthy();

    // Returning to Homelab restores the unsaved draft in the editor.
    fireEvent.click(screen.getByRole("button", { name: /Homelab · homelab Not set · Unsaved/ }));
    expect(
      (screen.getByRole("textbox", { name: "Markdown" }) as HTMLTextAreaElement).value,
    ).toBe("# Draft kept in memory");

    // Cancel on a dirty draft asks for confirmation before discarding.
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(screen.getByRole("button", { name: /Homelab · homelab Not set$/ })).toBeTruthy();

    // Delete confirmation focuses Cancel by default (UX-014).
    fireEvent.click(screen.getByRole("button", { name: /General · general Configured/ }));
    expect(await screen.findByText("General body.")).toBeTruthy();
    const deleteTrigger = screen.getByRole("button", { name: "Delete" });
    fireEvent.click(deleteTrigger);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("alertdialog", { name: "Confirm Prompt deletion" })).toBeNull();
    expect(screen.getByRole("dialog", { name: "Prompts" })).toBeTruthy();
    expect(document.activeElement).toBe(deleteTrigger);
  });

  it("owns Escape on deletion and discard confirmations and restores focus to their openers", async () => {
    const { hub } = storeClient([
      record("hub", "myrlet", "# Hub\n\nBe precise."),
      record("space:general", "general", "# General\n\nGeneral body."),
    ]);
    const { onClose } = renderModal(hub);

    fireEvent.click(await screen.findByRole("button", { name: /Homelab · homelab Not set/ }));
    expect(await screen.findByText("No Prompt set")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Create Prompt" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Markdown" }), {
      target: { value: "# Unsaved Homelab draft" },
    });
    fireEvent.click(screen.getByRole("button", { name: /General · general Configured/ }));
    expect(await screen.findByText("General body.")).toBeTruthy();

    const deleteTrigger = screen.getByRole("button", { name: "Delete" });
    deleteTrigger.focus();
    fireEvent.click(deleteTrigger);
    expect(screen.getByRole("alertdialog", { name: "Confirm Prompt deletion" })).toBeTruthy();
    expect(screen.queryByRole("alertdialog", { name: "Unsaved Prompt changes" })).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("alertdialog", { name: "Confirm Prompt deletion" })).toBeNull();
    expect(screen.queryByRole("alertdialog", { name: "Unsaved Prompt changes" })).toBeNull();
    expect(screen.getByRole("dialog", { name: "Prompts" })).toBeTruthy();
    expect(onClose).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(deleteTrigger);

    fireEvent.click(deleteTrigger);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("alertdialog", { name: "Confirm Prompt deletion" })).toBeNull();
    expect(document.activeElement).toBe(deleteTrigger);

    const closeTrigger = screen.getByRole("button", { name: "Close Prompts" });
    closeTrigger.focus();
    fireEvent.click(closeTrigger);
    const discard = screen.getByRole("alertdialog", { name: "Unsaved Prompt changes" });
    expect(document.activeElement).toBe(within(discard).getByRole("button", { name: "Keep editing" }));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("alertdialog", { name: "Unsaved Prompt changes" })).toBeNull();
    expect(screen.getByRole("dialog", { name: "Prompts" })).toBeTruthy();
    expect(onClose).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(closeTrigger);
  });
});
