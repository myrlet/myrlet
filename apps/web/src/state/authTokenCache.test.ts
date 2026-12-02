/**
 * Two-hour Admin session cache.
 *
 * The cache is the only persisted credential, so its contract is small and
 * exact: one origin-bound entry, an absolute expiry, and a silent no-op when
 * the browser blocks storage.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  AUTH_TOKEN_STORAGE_KEY,
  AUTH_TOKEN_TTL_MS,
  clearAuthToken,
  loadAuthToken,
  saveAuthToken,
} from "./authTokenCache";

const HUB = "https://hub.example:4140";
const OTHER_HUB = "https://other.example:4140";
const NOW = 1_700_000_000_000;

function cachedRaw(): string | null {
  return window.sessionStorage.getItem(AUTH_TOKEN_STORAGE_KEY);
}

beforeEach(() => {
  window.sessionStorage.clear();
});

afterEach(() => {
  vi.restoreAllMocks();
  window.sessionStorage.clear();
});

describe("authTokenCache", () => {
  it("keeps an accepted token for exactly two hours", () => {
    saveAuthToken(HUB, "admin-token", NOW);

    expect(loadAuthToken(NOW)?.token).toBe("admin-token");
    expect(loadAuthToken(NOW + 1)?.expiresAtMs).toBe(NOW + AUTH_TOKEN_TTL_MS);

    const lastValidMoment = NOW + AUTH_TOKEN_TTL_MS - 1;
    expect(loadAuthToken(lastValidMoment)?.token).toBe("admin-token");
  });

  it("discards the token at the two-hour expiry", () => {
    saveAuthToken(HUB, "admin-token", NOW);

    expect(loadAuthToken(NOW + AUTH_TOKEN_TTL_MS)).toBeNull();
    expect(cachedRaw()).toBeNull();
  });

  it("stores the Hub origin with the token", () => {
    saveAuthToken("", "same-origin-token", NOW);
    expect(loadAuthToken(NOW)?.baseUrl).toBe("");

    saveAuthToken(`  ${HUB}  `, "hub-token", NOW);
    expect(loadAuthToken(NOW)?.baseUrl).toBe(HUB);
  });

  it("replaces the previous session instead of accumulating origins", () => {
    saveAuthToken(OTHER_HUB, "other-token", NOW);
    saveAuthToken(HUB, "hub-token", NOW);

    expect(loadAuthToken(NOW)).toMatchObject({ baseUrl: HUB, token: "hub-token" });
  });

  it("clears the cached token on demand", () => {
    saveAuthToken(HUB, "admin-token", NOW);

    clearAuthToken();

    expect(cachedRaw()).toBeNull();
    expect(loadAuthToken(NOW)).toBeNull();
  });

  it("drops unreadable and incomplete entries instead of trusting them", () => {
    window.sessionStorage.setItem(AUTH_TOKEN_STORAGE_KEY, "{not json");
    expect(loadAuthToken(NOW)).toBeNull();
    expect(cachedRaw()).toBeNull();

    window.sessionStorage.setItem(
      AUTH_TOKEN_STORAGE_KEY,
      JSON.stringify({ baseUrl: HUB, token: "", expiresAtMs: NOW + AUTH_TOKEN_TTL_MS }),
    );
    expect(loadAuthToken(NOW)).toBeNull();
    expect(cachedRaw()).toBeNull();
  });

  it("never stores an empty token", () => {
    saveAuthToken(HUB, "", NOW);

    expect(cachedRaw()).toBeNull();
  });

  it("degrades to no cache when the browser blocks sessionStorage", () => {
    saveAuthToken(HUB, "admin-token", NOW);

    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("storage is blocked");
    });
    expect(loadAuthToken(NOW)).toBeNull();
  });

  it("does not throw when a storage write or removal fails", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("storage is full");
    });
    expect(() => saveAuthToken(HUB, "admin-token", NOW)).not.toThrow();

    vi.restoreAllMocks();
    vi.spyOn(Storage.prototype, "removeItem").mockImplementation(() => {
      throw new Error("storage is blocked");
    });
    expect(() => clearAuthToken()).not.toThrow();
  });
});
