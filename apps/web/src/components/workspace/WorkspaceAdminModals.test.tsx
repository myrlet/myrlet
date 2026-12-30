import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubApiError } from "../../api/http";
import { deferred } from "../../test/fixtures";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { WorkspaceAdminModals } from "./WorkspaceAdminModals";

afterEach(() => {
  cleanup();
  useWorkspaceStore.getState().resetWorkspaceUi();
});

function Settings({ hub }: { hub: WorkspaceHub }) {
  const surface = useWorkspaceStore(state => state.surface?.kind);
  return <WorkspaceAdminModals surface={surface} theme="system" onChangeTheme={vi.fn()} hub={hub} spaces={[]} canWrite
    settingsTriggerRef={{ current: null }} onClose={vi.fn()} onCopyText={vi.fn()} />;
}

function setup() {
  const role = { tags: [], routing: {}, execution: {}, updatedAtMs: 1 };
  const client = {
    listRoles: vi.fn().mockResolvedValue({ roles: [
      { ...role, name: "first" },
      { ...role, name: "dev-codex", promptKey: "dev-rust" },
    ] }),
    listPrompts: vi.fn().mockResolvedValue({ prompts: [] }),
    getPrompt: vi.fn().mockResolvedValue({
      id: "dev-rust", name: "dev-rust", text: "Rust instructions", updatedAtMs: 1, createdAtMs: 1,
    }),
  };
  const hub = {
    clientRef: { current: client }, workers: [], adminAuthorization: "confirmed",
    settings: null, updateSecurityTrust: vi.fn().mockResolvedValue({ requireWorkerApproval: true }),
  } as unknown as WorkspaceHub;
  return { hub, client };
}

async function inspect(hub: WorkspaceHub) {
  useWorkspaceStore.getState().openOverlay("roles");
  render(<Settings hub={hub} />);
  fireEvent.click(await screen.findByRole("button", { name: /dev-codex/ }));
  fireEvent.click(screen.getByRole("button", { name: "dev-rust" }));
}

it("opens the exact linked Prompt despite a stale catalog and restores the originating Role once", async () => {
  const { hub, client } = setup();
  await inspect(hub);
  await screen.findByText("Rust instructions");
  expect(client.getPrompt.mock.calls.map(([key]) => key)).toEqual(["dev-rust"]);
  fireEvent.click(screen.getByRole("button", { name: "Roles" }));
  await screen.findByRole("heading", { name: "dev-codex" });
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "dev-rust" })));
  fireEvent.click(screen.getByRole("button", { name: "Prompts" }));
  await waitFor(() => expect(client.getPrompt).toHaveBeenCalledWith("hub", expect.anything()));
  fireEvent.click(screen.getByRole("button", { name: "Roles" }));
  await screen.findByRole("heading", { name: "first" });
});

it("shows the missing key without opening a Hub editor", async () => {
  const { hub, client } = setup();
  client.getPrompt.mockRejectedValue(new HubApiError(404, "NotFound", "missing"));
  await inspect(hub);
  await screen.findByText(/Referenced prompt not found.*dev-rust/);
  expect(client.getPrompt.mock.calls.map(([key]) => key)).toEqual(["dev-rust"]);
  expect(screen.queryByRole("button", { name: /Create|Edit/ })).toBeNull();
});

it("keeps unknown approval distinct from automatic approval and writes the selected Hub policy", async () => {
  const { hub } = setup();
  useWorkspaceStore.getState().openOverlay("roles");
  const view = render(<Settings hub={hub} />);
  fireEvent.click(await screen.findByRole("button", { name: "Worker Approval Policy" }));
  expect(screen.getByText(/policy unavailable/)).toBeTruthy();
  expect(screen.queryByText("Automatic approval")).toBeNull();
  const save = deferred<never>();
  vi.mocked(hub.updateSecurityTrust).mockReturnValueOnce(save.promise);
  view.rerender(<Settings hub={{ ...hub, settings: { requireWorkerApproval: false } }} />);
  fireEvent.click(screen.getByRole("button", { name: "Automatic approval" }));
  const item = await screen.findByRole("menuitemcheckbox", { name: "Require Worker approval" });
  fireEvent.click(item);
  expect(screen.getByText("Saving policy…")).toBeTruthy();
  expect(item.getAttribute("aria-disabled")).toBe("true");
  fireEvent.click(item);
  expect(hub.updateSecurityTrust).toHaveBeenCalledExactlyOnceWith({ requireWorkerApproval: true });
  save.reject(new Error("Policy update refused"));
  await screen.findByText("Policy update refused");
  expect(item.getAttribute("aria-disabled")).not.toBe("true");
});
