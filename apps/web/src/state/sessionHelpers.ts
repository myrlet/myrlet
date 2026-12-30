/** Session helpers shared by the Hub session hook. */

import { HubApiError } from "../api/http";

const POST_LOGIN_SEARCH_KEY = "myrlet:post-login-search";

/** Carry only workspace navigation across the native form POST, never the form fields. */
export function rememberLoginRoute() {
  try {
    const params = new URLSearchParams(window.location.search);
    const route = new URLSearchParams();
    for (const key of ["space", "view", "group", "panel", "section", "msg", "task", "tab", "round"]) {
      const value = params.get(key);
      if (value) route.set(key, value);
    }
    if (route.size) window.sessionStorage.setItem(POST_LOGIN_SEARCH_KEY, route.toString());
    else window.sessionStorage.removeItem(POST_LOGIN_SEARCH_KEY);
  } catch {
    // A blocked storage API must not prevent sign-in.
  }
}

/** The Hub redirects to / on success. Explicit links take precedence over a pending route. */
export function restoreLoginRoute() {
  try {
    const saved = window.sessionStorage.getItem(POST_LOGIN_SEARCH_KEY);
    if (!saved) return;
    window.sessionStorage.removeItem(POST_LOGIN_SEARCH_KEY);
    if (!window.location.search) {
      const url = new URL(window.location.href);
      url.search = saved;
      window.history.replaceState(null, "", url);
    }
  } catch {
    // Continue with the current URL in restricted browsing contexts.
  }
}

/** Same-origin unless the page has no usable origin (tests, SSR). */
export function defaultBaseUrl(): string {
  if (typeof window === "undefined" || typeof window.location === "undefined") {
    return "";
  }
  const origin = window.location.origin;
  return origin === "null" ? "" : origin;
}

/** Connection-attempt wording, distinct from a command failure. */
export function describeConnectionError(error: unknown): string {
  if (error instanceof HubApiError) {
    if (error.status === 401) {
      return "The Hub rejected this Admin Bearer Token. Check the token and try again.";
    }
    if (error.status === 0) {
      return "The Hub could not be reached. Check the Hub URL and that the Hub is running.";
    }
    return error.message;
  }
  if (error instanceof Error) {
    return error.message;
  }
  return "The Hub connection could not be established.";
}
