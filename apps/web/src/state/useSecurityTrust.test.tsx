/**
 * Authoritative Admin authorization.
 *
 * The Admin-only Security & Trust read proves Admin authority; an explicit 403
 * proves it is absent; a transient/network failure proves neither and must not
 * promote or demote the session.
 */

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import { useSecurityTrust } from "./useSecurityTrust";

afterEach(cleanup);

function client(resolve: () => Promise<{ requireWorkerApproval: boolean }>): HubClient {
  return {
    getSecurityTrust: vi.fn(resolve),
  } as unknown as HubClient;
}

function setup(read: () => Promise<{ requireWorkerApproval: boolean }> = async () => ({
  requireWorkerApproval: false,
})) {
  const hub = client(read);
  const clientRef = { current: hub as HubClient | null };
  const failSession = vi.fn();
  const hook = renderHook(() => useSecurityTrust({ clientRef, failSession }));
  return { hub, clientRef, failSession, ...hook };
}

describe("useSecurityTrust Admin authorization", () => {
  it("confirms Admin authority from a successful policy read", async () => {
    const { result, hub } = setup(async () => ({ requireWorkerApproval: true }));
    await act(async () => {
      await result.current.loadSettings(hub);
    });

    expect(result.current.adminAuthorization).toBe("confirmed");
    expect(result.current.settings?.requireWorkerApproval).toBe(true);
    expect(result.current.settingsError).toBeNull();
  });

  it("records an explicit 403 as denied authority, not a transient failure", async () => {
    const { result, hub } = setup(async () => {
      throw new HubApiError(403, "Forbidden", "Admin token required");
    });
    await act(async () => {
      await result.current.loadSettings(hub);
    });

    expect(result.current.adminAuthorization).toBe("denied");
    expect(result.current.settings).toBeNull();
    expect(result.current.settingsError).toContain("Admin token required");
  });

  it("stays unknown after a transient failure from the initial state", async () => {
    const { result, hub } = setup(async () => {
      throw new HubApiError(503, "Unavailable", "settings are unavailable");
    });
    await act(async () => {
      await result.current.loadSettings(hub);
    });

    expect(result.current.adminAuthorization).toBe("unknown");
    expect(result.current.settings).toBeNull();
    expect(result.current.settingsError).toContain("settings are unavailable");
  });

  it("does not demote confirmed Admin authority on a transient failure", async () => {
    const { result, hub } = setup(
      vi
        .fn()
        .mockResolvedValueOnce({ requireWorkerApproval: false })
        .mockRejectedValueOnce(new HubApiError(503, "Unavailable", "network")),
    );
    await act(async () => {
      await result.current.loadSettings(hub);
    });
    expect(result.current.adminAuthorization).toBe("confirmed");

    await act(async () => {
      await result.current.loadSettings(hub);
    });
    expect(result.current.adminAuthorization).toBe("confirmed");
    expect(result.current.settings?.requireWorkerApproval).toBe(false);
    expect(result.current.settingsError).toContain("network");
  });

  it("records a later explicit 403 as a demotion", async () => {
    const { result, hub } = setup(
      vi
        .fn()
        .mockResolvedValueOnce({ requireWorkerApproval: false })
        .mockRejectedValueOnce(new HubApiError(403, "Forbidden", "owner")),
    );
    await act(async () => {
      await result.current.loadSettings(hub);
    });
    await act(async () => {
      await result.current.loadSettings(hub);
    });

    expect(result.current.adminAuthorization).toBe("denied");
    expect(result.current.settings).toBeNull();
  });

  it("ends the session on 401 instead of guessing authority", async () => {
    const { result, hub, failSession } = setup(async () => {
      throw new HubApiError(401, "Unauthorized", "expired");
    });
    await act(async () => {
      await result.current.loadSettings(hub);
    });

    expect(failSession).toHaveBeenCalledWith(hub);
    expect(result.current.adminAuthorization).toBe("unknown");
  });

  it("ignores a response from a replaced session", async () => {
    let resolve!: (value: { requireWorkerApproval: boolean }) => void;
    const { result, hub, clientRef } = setup(
      () =>
        new Promise<{ requireWorkerApproval: boolean }>((settle) => {
          resolve = settle;
        }),
    );
    const read = result.current.loadSettings(hub);
    clientRef.current = { getSecurityTrust: vi.fn() } as unknown as HubClient;

    await act(async () => {
      resolve({ requireWorkerApproval: true });
      await read;
    });
    expect(result.current.adminAuthorization).toBe("unknown");
    expect(result.current.settings).toBeNull();
  });

  it("resets authority with the session", async () => {
    const { result, hub } = setup(async () => ({ requireWorkerApproval: true }));
    await act(async () => {
      await result.current.loadSettings(hub);
    });
    act(() => result.current.clearSettings());
    expect(result.current.adminAuthorization).toBe("unknown");
    expect(result.current.settings).toBeNull();
  });
});
