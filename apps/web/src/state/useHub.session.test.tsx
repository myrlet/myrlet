/**
 * Admin session restore, expiry, origin isolation, and clearing.
 *
 * `useHub` writes the two-hour cache only after the Hub accepts a token, and it
 * must drop the entry on disconnect and on every HTTP 401. A reload is the only
 * restore point, so mounting with a valid entry reconnects without a paste.
 */

import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { HubApiError } from "../api/client";
import type { GlobalSnapshot, SecurityTrustSettings, Workspace } from "../api/types";
import {
  AUTH_TOKEN_STORAGE_KEY,
  AUTH_TOKEN_TTL_MS,
  loadAuthToken,
  saveAuthToken,
} from "./authTokenCache";
import { useHub } from "./useHub";

const HUB = "https://hub.example:4140";
const OTHER_HUB = "https://other.example:4140";

const control = vi.hoisted(() => ({
  snapshot: vi.fn(),
  settings: vi.fn(),
  workspaces: vi.fn(),
  openEvents: vi.fn(),
  clients: [] as { baseUrl: string; token: string }[],
}));

vi.mock("../api/client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/client")>();

  class MockHubClient {
    readonly baseUrl: string;
    readonly token: string;

    constructor(options: { baseUrl: string; token: string }) {
      this.baseUrl = options.baseUrl;
      this.token = options.token;
      control.clients.push({ baseUrl: options.baseUrl, token: options.token });
    }

    getSnapshot(): Promise<GlobalSnapshot> {
      return control.snapshot(this);
    }

    getSecurityTrust(): Promise<SecurityTrustSettings> {
      return control.settings(this);
    }

    listWorkspaces(): Promise<{ workspaces: Workspace[] }> {
      return control.workspaces(this);
    }

    openEvents(
      cursor: number | null,
      signal: AbortSignal,
      handlers: { onOpen?: () => void; onEvent: (event: { seq: number }) => void },
    ): Promise<string> {
      return control.openEvents(this, cursor, signal, handlers);
    }
  }

  return { ...actual, HubClient: MockHubClient };
});

function snapshot(eventCursor: number): GlobalSnapshot {
  return {
    schemaVersion: "myrlet.snapshot/v1",
    generatedAtMs: 1,
    eventCursor,
    tasksTruncated: false,
    totalTasks: 0,
    workers: [],
    tasks: [],
  };
}

function cachedRaw(): string | null {
  return window.sessionStorage.getItem(AUTH_TOKEN_STORAGE_KEY);
}

beforeEach(() => {
  window.sessionStorage.clear();
  control.clients.length = 0;
  control.snapshot.mockReset();
  control.settings.mockReset();
  control.workspaces.mockReset();
  control.openEvents.mockReset();

  control.snapshot.mockResolvedValue(snapshot(1));
  control.settings.mockResolvedValue({ requireWorkerApproval: false });
  control.workspaces.mockResolvedValue({ workspaces: [] });
  control.openEvents.mockImplementation(
    (
      _client: unknown,
      _cursor: number | null,
      signal: AbortSignal,
      handlers: { onOpen?: () => void },
    ) =>
      new Promise<string>((resolve) => {
        handlers.onOpen?.();
        if (signal.aborted) {
          resolve("aborted");
          return;
        }
        signal.addEventListener("abort", () => resolve("aborted"), { once: true });
      }),
  );
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  window.sessionStorage.clear();
});

describe("useHub Admin session cache", () => {
  it("restores a cached token and reconnects after a page reload", async () => {
    saveAuthToken(HUB, "cached-token");

    const { result } = renderHook(() => useHub());

    await waitFor(() => expect(result.current.session).not.toBeNull());
    expect(control.clients).toEqual([{ baseUrl: HUB, token: "cached-token" }]);
    expect(result.current.connection).toBe("connected");
    expect(result.current.baseUrl).toBe(HUB);
  });

  it("does not extend the two-hour window on a reload", async () => {
    const acceptedAt = Date.now() - 60 * 60 * 1000;
    saveAuthToken(HUB, "cached-token", acceptedAt);

    const { result } = renderHook(() => useHub());

    await waitFor(() => expect(result.current.session).not.toBeNull());
    expect(loadAuthToken()?.expiresAtMs).toBe(acceptedAt + AUTH_TOKEN_TTL_MS);
  });

  it("does not reuse an expired token and requires a new connect", async () => {
    saveAuthToken(HUB, "stale-token", Date.now() - AUTH_TOKEN_TTL_MS - 1);

    const { result } = renderHook(() => useHub());

    expect(result.current.session).toBeNull();
    expect(control.clients).toHaveLength(0);
    expect(cachedRaw()).toBeNull();
  });

  it("never pairs a cached token with another Hub origin", async () => {
    saveAuthToken(OTHER_HUB, "foreign-token");

    const { result } = renderHook(() => useHub());

    // The restore targets the origin the token was accepted for, never the
    // page origin, and never a Hub the operator has not connected to.
    await waitFor(() => expect(result.current.session).not.toBeNull());
    expect(control.clients).toEqual([{ baseUrl: OTHER_HUB, token: "foreign-token" }]);
    expect(control.clients.some((client) => client.baseUrl === window.location.origin)).toBe(
      false,
    );

    // Pointing the app at a different Hub needs a fresh token; the cached one
    // is not reused and the cache now belongs to the new origin.
    await act(async () => {
      expect(await result.current.connect(HUB, "fresh-token")).toBe(true);
    });
    expect(control.clients.at(-1)).toEqual({ baseUrl: HUB, token: "fresh-token" });
    expect(loadAuthToken()?.baseUrl).toBe(HUB);
  });

  it("clears the cached token when the restored session is rejected with 401", async () => {
    saveAuthToken(HUB, "revoked-token");
    control.snapshot.mockRejectedValueOnce(
      new HubApiError(401, "Unauthorized", "the token was rejected"),
    );

    const { result } = renderHook(() => useHub());

    await waitFor(() => expect(result.current.error).not.toBeNull());
    expect(result.current.session).toBeNull();
    expect(result.current.connection).toBe("disconnected");
    expect(cachedRaw()).toBeNull();
  });

  it("clears the cached token when a live session is rejected with 401", async () => {
    saveAuthToken(HUB, "cached-token");
    const { result } = renderHook(() => useHub());
    await waitFor(() => expect(result.current.session).not.toBeNull());

    control.snapshot.mockRejectedValueOnce(
      new HubApiError(401, "Unauthorized", "the token was rejected"),
    );
    await act(async () => {
      await result.current.refresh();
    });

    expect(result.current.session).toBeNull();
    expect(cachedRaw()).toBeNull();
  });

  it("clears the cached token on explicit disconnect", async () => {
    saveAuthToken(HUB, "cached-token");
    const { result } = renderHook(() => useHub());
    await waitFor(() => expect(result.current.session).not.toBeNull());

    act(() => {
      result.current.disconnect();
    });

    expect(result.current.session).toBeNull();
    expect(cachedRaw()).toBeNull();
  });

  it("caches an accepted token for two hours and nothing for a failed connect", async () => {
    const { result } = renderHook(() => useHub());

    await act(async () => {
      expect(await result.current.connect(HUB, "manual-token")).toBe(true);
    });
    const cached = loadAuthToken();
    expect(cached?.token).toBe("manual-token");
    expect(cached?.baseUrl).toBe(HUB);
    expect(cached?.expiresAtMs).toBeGreaterThan(Date.now() + AUTH_TOKEN_TTL_MS - 1_000);

    control.snapshot.mockRejectedValueOnce(
      new HubApiError(401, "Unauthorized", "the token was rejected"),
    );
    await act(async () => {
      expect(await result.current.connect(HUB, "wrong-token")).toBe(false);
    });
    expect(cachedRaw()).toBeNull();
  });
});
