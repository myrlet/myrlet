/** Admin access management: one-time per-device CLI credential issuance and revocation. */

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubApiError } from "../api/http";
import { SettingsWorkbenchNavContext } from "../shared/ui/SettingsDialog";
import { deferred } from "../test/fixtures";
import { AdminAccessPanel } from "./AdminAccessPanel";

afterEach(cleanup);

interface PanelClient {
  issueAdminCredential: ReturnType<typeof vi.fn>;
  listAdminCredentials: ReturnType<typeof vi.fn>;
  revokeAdminCredential: ReturnType<typeof vi.fn>;
}

function client(overrides: Partial<PanelClient> = {}): PanelClient {
  const base: PanelClient = {
    issueAdminCredential: vi.fn().mockResolvedValue({
      credentialId: "adm_issued",
      credential: "secret-shown-once",
    }),
    listAdminCredentials: vi.fn().mockResolvedValue({
      credentials: [{ credentialId: "adm_1", createdAtMs: 1 }],
    }),
    revokeAdminCredential: vi.fn().mockResolvedValue(undefined),
  };
  return { ...base, ...overrides };
}

describe("AdminAccessPanel", () => {
  it("lists issued credentials and the device-authorization request UI is gone", async () => {
    render(<AdminAccessPanel open onClose={() => {}} client={client() as never} />);
    expect(await screen.findByText("adm_1")).toBeTruthy();
    expect(screen.queryByText(/pending CLI devices/i)).toBeNull();
    expect(screen.queryByText(/approve/i)).toBeNull();
    expect(document.body.textContent).not.toContain("Bearer");
    expect(document.body.textContent).not.toContain("secret-shown-once");
  });

  it("issues one credential and displays the secret once", async () => {
    const hub = client();
    render(<AdminAccessPanel open onClose={() => {}} client={hub as never} />);
    await screen.findByText("adm_1");
    fireEvent.click(screen.getByRole("button", { name: /issue credential/i }));
    await waitFor(() => expect(hub.issueAdminCredential).toHaveBeenCalledTimes(1));
    expect(await screen.findByTestId("issued-admin-credential")).toBeTruthy();
    expect(screen.getByText("secret-shown-once")).toBeTruthy();
    expect(screen.getByText(/adm_issued/)).toBeTruthy();
    // The old approve/deny client methods are not part of the panel.
    expect((hub as unknown as Record<string, unknown>).approveAdminDeviceRequest).toBeUndefined();
  });

  it("guards dismissal, section changes and repeat submits while issuing and until the secret is stored", async () => {
    const response = deferred<{ credentialId: string; credential: string }>();
    const hub = client({ issueAdminCredential: vi.fn().mockReturnValue(response.promise) });
    const onClose = vi.fn();
    const onSelect = vi.fn();
    render(
      <SettingsWorkbenchNavContext.Provider value={{
        activeId: "adminAccess", onSelect,
        items: [{ id: "spaces", label: "Spaces", group: "Spaces & Work", icon: null }],
      }}>
        <AdminAccessPanel open onClose={onClose} client={hub as never} />
      </SettingsWorkbenchNavContext.Provider>,
    );
    await screen.findByText("adm_1");
    const issue = screen.getByRole("button", { name: "Issue credential" }) as HTMLButtonElement;
    const form = screen.getByRole("form", { name: "Issue CLI credential" });
    const spaces = screen.getByRole("button", { name: "Spaces" });
    const close = screen.getByRole("button", { name: "Close Admin access" });
    fireEvent.click(issue);
    expect(issue.disabled).toBe(true);
    fireEvent.submit(form);
    fireEvent.click(close);
    fireEvent.click(spaces);
    expect(onSelect).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();

    await act(async () => response.resolve({ credentialId: "adm_new", credential: "shown once" }));
    expect(issue.disabled).toBe(true);
    fireEvent.submit(form);
    expect(hub.issueAdminCredential).toHaveBeenCalledTimes(1);
    fireEvent.click(close);
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Keep open" }));
    expect(screen.getByTestId("issued-admin-credential").textContent).toBe("shown once");
    fireEvent.click(spaces);
    expect(onSelect).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Close anyway" }));
    expect(onSelect).toHaveBeenCalledWith("spaces");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("allows issuing again after explicit storage and honors confirmed dismissal", async () => {
    const onClose = vi.fn();
    const hub = client();
    render(<AdminAccessPanel open onClose={onClose} client={hub as never} />);
    await screen.findByText("adm_1");
    const issue = screen.getByRole("button", { name: "Issue credential" });
    fireEvent.click(issue);
    fireEvent.click(await screen.findByRole("button", { name: "Stored it" }));
    expect(screen.queryByTestId("issued-admin-credential")).toBeNull();
    fireEvent.click(issue);
    expect(hub.issueAdminCredential).toHaveBeenCalledTimes(2);
    await screen.findByTestId("issued-admin-credential");
    fireEvent.click(screen.getByRole("button", { name: "Close Admin access" }));
    fireEvent.click(screen.getByRole("button", { name: "Close anyway" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("refreshes issued credentials when another administrator revokes one", async () => {
    const hub = client();
    const panel = (revision: number) => <AdminAccessPanel open revision={revision} onClose={() => {}} client={hub as never} />;
    const view = render(panel(0));
    await screen.findByText("adm_1");
    hub.listAdminCredentials.mockResolvedValue({ credentials: [] });
    view.rerender(panel(1));
    await waitFor(() => expect(screen.queryByText("adm_1")).toBeNull());
    expect(hub.listAdminCredentials).toHaveBeenCalledTimes(2);
    view.unmount();
  });

  it("revokes one credential after inline confirmation", async () => {
    const hub = client();
    render(<AdminAccessPanel open onClose={() => {}} client={hub as never} />);
    await screen.findByText("adm_1");
    fireEvent.click(screen.getByRole("button", { name: /^revoke$/i }));
    expect(hub.revokeAdminCredential).not.toHaveBeenCalled();
    const confirmation = screen.getByRole("group", { name: "Confirm revoke adm_1" });
    expect(confirmation.closest("li")).toBeNull();
    expect(confirmation.textContent).toContain("lose access immediately");
    fireEvent.click(screen.getByRole("button", { name: /confirm revoke/i }));
    await waitFor(() =>
      expect(hub.revokeAdminCredential).toHaveBeenCalledWith("adm_1"),
    );
  });

  it("cancels inline revoke confirmation on Escape and restores focus", async () => {
    const hub = client();
    render(<AdminAccessPanel open onClose={() => {}} client={hub as never} />);
    await screen.findByText("adm_1");
    const trigger = screen.getByRole("button", { name: /^revoke$/i });
    trigger.focus();
    fireEvent.click(trigger);
    const cancel = screen.getByRole("button", { name: "Cancel" });
    expect(document.activeElement).toBe(cancel);
    fireEvent.keyDown(cancel, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Confirm revoke" }));
    fireEvent.keyDown(document.activeElement!, { key: "Tab" });
    expect(document.activeElement).toBe(cancel);
    fireEvent.keyDown(cancel, { key: "Escape" });
    expect(screen.queryByRole("group", { name: /Confirm revoke/ })).toBeNull();
    expect(screen.getByRole("dialog", { name: "Admin access" })).toBeTruthy();
    expect(document.activeElement).toBe(trigger);
    expect(hub.revokeAdminCredential).not.toHaveBeenCalled();
  });

  it("supports scoped tier & label issuance, lists them, and provides a secret-free CLI login snippet", async () => {
    const onCopyText = vi.fn();
    const hub = client({
      issueAdminCredential: vi.fn().mockResolvedValue({
        credentialId: "adm_ro1",
        credential: "adm_ro1.super-secret-token",
        tier: "readonly",
        label: "CI observer",
      }),
      listAdminCredentials: vi.fn().mockResolvedValue({
        credentials: [
          { credentialId: "adm_ro1", tier: "readonly", label: "CI observer", createdAtMs: 10 },
        ],
      }),
    });
    render(
      <AdminAccessPanel
        open
        baseUrl="https://hub.example.test"
        onCopyText={onCopyText}
        onClose={() => {}}
        client={hub as never}
      />,
    );
    expect(await screen.findByText("adm_ro1")).toBeTruthy();
    expect(screen.getByText("CI observer")).toBeTruthy();

    fireEvent.click(screen.getByRole("radio", { name: "readonly" }));
    fireEvent.change(screen.getByPlaceholderText("e.g. MacBook Air"), { target: { value: "x".repeat(65) } });
    expect(screen.getByRole("alert").textContent).toContain("64 UTF-8 bytes");
    expect((screen.getByRole("button", { name: /issue credential/i }) as HTMLButtonElement).disabled).toBe(true);

    fireEvent.change(screen.getByPlaceholderText("e.g. MacBook Air"), { target: { value: "CI observer" } });
    fireEvent.click(screen.getByRole("button", { name: /issue credential/i }));
    await waitFor(() =>
      expect(hub.issueAdminCredential).toHaveBeenCalledWith({ tier: "readonly", label: "CI observer" }),
    );
    const loginCmd = await screen.findByTestId("cli-login-command");
    expect(loginCmd.textContent).toBe("myrlet login --hub-url https://hub.example.test");
    expect(loginCmd.textContent).not.toContain("super-secret-token");
    fireEvent.click(screen.getByRole("button", { name: /copy login command/i }));
    expect(onCopyText).toHaveBeenCalledWith("CLI login command", "myrlet login --hub-url https://hub.example.test");
  });

  it("distinguishes read-only inspection from permission loss without a false empty state", async () => {
    const hub = client();
    const panel = (revision: number) => <AdminAccessPanel open onClose={vi.fn()} client={hub as never}
      canManage={revision > 0} revision={revision} />;
    const { rerender } = render(panel(0));
    await screen.findByText("adm_1");
    expect(screen.getByRole("status").textContent).toContain("Read only");
    expect(screen.queryByRole("button", { name: "Revoke" })).toBeNull();
    hub.listAdminCredentials.mockRejectedValueOnce(new HubApiError(403, "Forbidden", "Denied"));
    rerender(panel(1));
    await screen.findByRole("alert");
    expect(screen.queryByText("adm_1")).toBeNull();
    expect(screen.queryByRole("form")).toBeNull();
    expect(screen.queryByText("No CLI credential is issued.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Refresh Admin access" }));
    expect(await screen.findByRole("button", { name: "Revoke" })).toBeTruthy();
  });

  it("ignores a late issuance across close and reopen with the same client", async () => {
    const late = deferred<{ credentialId: string; credential: string }>();
    const current = deferred<{ credentialId: string; credential: string }>();
    const hub = client({ issueAdminCredential: vi.fn().mockReturnValueOnce(late.promise).mockReturnValueOnce(current.promise) });
    const panel = (open: boolean) => <AdminAccessPanel open={open} onClose={vi.fn()} client={hub as never} />;
    const { rerender } = render(panel(true));
    await screen.findByText("adm_1");
    fireEvent.click(screen.getByRole("button", { name: "Issue credential" }));
    rerender(panel(false));
    rerender(panel(true));
    await screen.findByText("adm_1");
    fireEvent.click(screen.getByRole("button", { name: "Issue credential" }));
    await act(async () => late.resolve({ credentialId: "old", credential: "old sample" }));
    expect(screen.queryByTestId("issued-admin-credential")).toBeNull();
    await act(async () => current.resolve({ credentialId: "new", credential: "new sample" }));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Copy credential" }));
    fireEvent.click(screen.getByRole("button", { name: "Stored it" }));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Issue credential" })));
  });

  it("does not report successful copying when only dispatch to the workspace is known", async () => {
    const onCopyText = vi.fn();
    render(<AdminAccessPanel open onClose={vi.fn()} client={client() as never} onCopyText={onCopyText} />);
    await screen.findByText("adm_1");
    fireEvent.click(screen.getByRole("button", { name: "Issue credential" }));
    fireEvent.click(await screen.findByRole("button", { name: "Copy credential" }));
    expect(onCopyText).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("Copied")).toBeNull();
  });

  it("clears sensitive rows and rejects a late list after a write loses authorization", async () => {
    const stale = deferred<{ credentials: { credentialId: string; createdAtMs: number }[] }>();
    const hub = client({ revokeAdminCredential: vi.fn().mockRejectedValue(new HubApiError(401, "Unauthorized", "Expired")) });
    render(<AdminAccessPanel open onClose={vi.fn()} client={hub as never} />);
    await screen.findByText("adm_1");
    fireEvent.click(screen.getByRole("button", { name: "Issue credential" }));
    await screen.findByTestId("issued-admin-credential");
    hub.listAdminCredentials.mockReturnValueOnce(stale.promise);
    fireEvent.click(screen.getByRole("button", { name: "Refresh Admin access" }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm revoke" }));
    await screen.findByRole("alert");
    await act(async () => stale.resolve({ credentials: [{ credentialId: "adm_1", createdAtMs: 1 }] }));
    expect(screen.queryByTestId("issued-admin-credential")).toBeNull();
    expect(screen.queryByText("adm_1")).toBeNull();
    expect(screen.queryByRole("form")).toBeNull();
  });
});
