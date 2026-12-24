import { useCallback, useRef, useState } from "react";

/**
 * Deduplicated server-side Web Admin logout.
 *
 * Keeps the local session mounted if the Hub rejects or cannot be reached so
 * the operator can retry rather than hiding a still-active browser cookie.
 */
export function useHubLogout(onLoggedOut: () => void) {
  const [logoutError, setLogoutError] = useState<string | null>(null);
  const [logoutPending, setLogoutPending] = useState(false);
  const inFlightRef = useRef<Promise<void> | null>(null);

  const logout = useCallback(async () => {
    if (inFlightRef.current) {
      return inFlightRef.current;
    }
    setLogoutError(null);
    setLogoutPending(true);
    const request = (async () => {
      let failure: string | null = null;
      try {
        const response = await fetch("/v1/auth/web/logout", {
          method: "POST",
          credentials: "same-origin",
        });
        if (!response.ok) {
          failure = `Sign-out failed (HTTP ${response.status}). This browser may still be signed in; retry to end the session.`;
        }
      } catch {
        failure = "Sign-out failed: the Hub could not be reached. This browser may still be signed in; retry to end the session.";
      }
      if (failure !== null) {
        setLogoutError(failure);
        return;
      }
      onLoggedOut();
    })();
    inFlightRef.current = request;
    try {
      await request;
    } finally {
      if (inFlightRef.current === request) {
        inFlightRef.current = null;
        setLogoutPending(false);
      }
    }
  }, [onLoggedOut]);

  const clearLogoutError = useCallback(() => setLogoutError(null), []);

  return { logout, logoutError, logoutPending, clearLogoutError };
}
