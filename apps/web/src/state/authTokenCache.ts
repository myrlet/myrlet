/**
 * Two-hour Admin Bearer Token session for the Web UI.
 *
 * `AuthGate`/`useHub` keep the token in React memory, which a page reload
 * discards. This module owns the only persisted credential: one
 * `sessionStorage` entry holding the token, the Hub base URL that accepted it,
 * and an absolute expiry. It is never written to `localStorage`, cookies, URLs,
 * or logs. The entry is always the pair (Hub origin, token), so a restore
 * reconnects to that origin and the token is never paired with another one.
 *
 * `sessionStorage` (not `localStorage`) is deliberate: the session ends with
 * the tab even when the two-hour expiry has not passed.
 */

/** Appearance and Board layout own `myrlet.theme` and `myrlet.atlas.positions`. */
export const AUTH_TOKEN_STORAGE_KEY = "myrlet.authToken";

/** A cached Admin session is valid for exactly two hours after it was accepted. */
export const AUTH_TOKEN_TTL_MS = 2 * 60 * 60 * 1000;

export interface CachedAuthToken {
  /** Normalized Hub base URL the token was accepted for (`""` = same-origin). */
  readonly baseUrl: string;
  readonly token: string;
  /** Absolute Unix milliseconds; the token is unusable at or after this stamp. */
  readonly expiresAtMs: number;
}

/** `sessionStorage`, or `null` when the browser blocks it. */
function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.sessionStorage;
  } catch {
    return null;
  }
}

function parseEntry(raw: string | null): CachedAuthToken | null {
  if (raw === null) {
    return null;
  }
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const record = value as Record<string, unknown>;
  const baseUrl = record.baseUrl;
  const token = record.token;
  const expiresAtMs = record.expiresAtMs;
  if (
    typeof baseUrl !== "string" ||
    typeof token !== "string" ||
    token === "" ||
    typeof expiresAtMs !== "number" ||
    !Number.isFinite(expiresAtMs)
  ) {
    return null;
  }
  return { baseUrl, token, expiresAtMs };
}

/** Discard the cached session; a no-op when storage is unavailable. */
export function clearAuthToken(): void {
  try {
    storage()?.removeItem(AUTH_TOKEN_STORAGE_KEY);
  } catch {
    // A blocked or failing storage removal must never break the live session.
  }
}

/**
 * Persist an accepted token for `baseUrl` until `now + 2h`. Only a token the
 * Hub has accepted belongs here, and only one entry is ever stored, so a new
 * connect replaces the previous session instead of adding another.
 */
export function saveAuthToken(baseUrl: string, token: string, now = Date.now()): void {
  const store = storage();
  if (!store || token === "") {
    return;
  }
  const entry: CachedAuthToken = {
    baseUrl: baseUrl.trim(),
    token,
    expiresAtMs: now + AUTH_TOKEN_TTL_MS,
  };
  try {
    store.setItem(AUTH_TOKEN_STORAGE_KEY, JSON.stringify(entry));
  } catch {
    // The session still works in memory; only reload recovery is lost.
  }
}

/**
 * The unexpired session, or `null`. An unreadable or expired entry is
 * discarded so the operator must connect again rather than reuse a stale
 * token. The returned `baseUrl` is the only origin its token may be sent to.
 */
export function loadAuthToken(now = Date.now()): CachedAuthToken | null {
  const store = storage();
  if (!store) {
    return null;
  }

  let raw: string | null;
  try {
    raw = store.getItem(AUTH_TOKEN_STORAGE_KEY);
  } catch {
    return null;
  }

  const entry = parseEntry(raw);
  if (entry === null) {
    if (raw !== null) {
      clearAuthToken();
    }
    return null;
  }

  if (entry.expiresAtMs <= now) {
    clearAuthToken();
    return null;
  }

  return entry;
}
