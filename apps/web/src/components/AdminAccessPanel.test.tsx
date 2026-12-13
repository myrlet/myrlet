/** Admin access management: pending CLI devices and issued credentials. */

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AdminAccessPanel } from "./AdminAccessPanel";

afterEach(cleanup);

interface PanelClient {
  listAdminDeviceRequests: ReturnType<typeof vi.fn>;
  listAdminCredentials: ReturnType<typeof vi.fn>;
  approveAdminDeviceRequest: ReturnType<typeof vi.fn>;
  denyAdminDeviceRequest: ReturnType<typeof vi.fn>;
  revokeAdminCredential: ReturnType<typeof vi.fn>;
}

function client(overrides: Partial<PanelClient> = {}): PanelClient {
  const base: PanelClient = {
    listAdminDeviceRequests: vi.fn().mockResolvedValue({
      requests: [
        {
          requestId: "req_1",
          userCode: "7K3M9QZX",
          createdAtMs: 1,
          expiresAtMs: 2,
        },
      ],
    }),
    listAdminCredentials: vi.fn().mockResolvedValue({
      credentials: [{ credentialId: "adm_1", createdAtMs: 1 }],
    }),
    approveAdminDeviceRequest: vi.fn().mockResolvedValue(undefined),
    denyAdminDeviceRequest: vi.fn().mockResolvedValue(undefined),
    revokeAdminCredential: vi.fn().mockResolvedValue(undefined),
  };
  return { ...base, ...overrides };
}

describe("AdminAccessPanel", () => {
  it("lists pending requests and issued credentials and never a token", async () => {
    render(<AdminAccessPanel open onClose={() => {}} client={client() as never} />);
    expect(await screen.findByText("7K3M9QZX")).toBeTruthy();
    expect(screen.getByText("req_1")).toBeTruthy();
    expect(screen.getByText("adm_1")).toBeTruthy();
    expect(document.body.textContent).not.toContain("Bearer");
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

  it("approves a pending request", async () => {
    const hub = client();
    render(<AdminAccessPanel open onClose={() => {}} client={hub as never} />);
    await screen.findByText("7K3M9QZX");
    fireEvent.click(screen.getByRole("button", { name: /approve/i }));
    await waitFor(() =>
      expect(hub.approveAdminDeviceRequest).toHaveBeenCalledWith("req_1"),
    );
  });

  it("revokes one credential after inline confirmation", async () => {
    const hub = client();
    render(<AdminAccessPanel open onClose={() => {}} client={hub as never} />);
    await screen.findByText("adm_1");
    fireEvent.click(screen.getByRole("button", { name: /^revoke$/i }));
    expect(hub.revokeAdminCredential).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /confirm revoke/i }));
    await waitFor(() =>
      expect(hub.revokeAdminCredential).toHaveBeenCalledWith("adm_1"),
    );
  });
});
