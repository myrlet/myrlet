/**
 * The single Hub-wide Security & Trust policy, and the authoritative Admin
 * authorization state that owns it.
 *
 * `GET/PATCH /v1/settings/security-trust` is Admin-only. A successful read is
 * proof that the live session is the Admin principal; an explicit `403` is
 * proof that it is not (for example an Owner-tier Worker credential). A
 * transient failure proves neither: it records why the policy is unavailable
 * but never promotes or demotes the session.
 *
 * A transient read failure keeps the last successfully read value visible. A
 * rejected token ends the session. A 403 clears the value because the current
 * tier cannot read it.
 */

import { useCallback, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { SecurityTrustSettings } from "../api/types";

/**
 * Authoritative Admin authority for the live session.
 *
 * - `confirmed`: the Admin-only policy read succeeded.
 * - `denied`: the Hub explicitly refused the Admin-only read (403).
 * - `unknown`: not read yet, or a transient/network failure; fail closed.
 */
export type AdminAuthorization = "unknown" | "confirmed" | "denied";

export function useSecurityTrust({
  clientRef,
  failSession,
}: {
  readonly clientRef: RefObject<HubClient | null>;
  readonly failSession: (client: HubClient) => void;
}) {
  const [settings, setSettings] = useState<SecurityTrustSettings | null>(null);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const [adminAuthorization, setAdminAuthorization] =
    useState<AdminAuthorization>("unknown");
  const revision = useRef(0);
  const commitSettings = useCallback((stored: SecurityTrustSettings) => {
    revision.current++;
    setSettings(stored);
    setSettingsError(null);
  }, []);

  const loadSettings = useCallback(
    async (client: HubClient, signal?: AbortSignal): Promise<void> => {
      const started = ++revision.current;
      try {
        const stored = await client.getSecurityTrust(signal);
        signal?.throwIfAborted();
        if (clientRef.current !== client || revision.current !== started) {
          return;
        }
        // Only the Admin principal may read this endpoint.
        setAdminAuthorization("confirmed");
        commitSettings(stored);
      } catch (settingsReadError) {
        signal?.throwIfAborted();
        if (clientRef.current !== client) {
          return;
        }
        if (settingsReadError instanceof HubApiError && settingsReadError.status === 401) {
          failSession(client);
          return;
        }
        if (settingsReadError instanceof HubApiError && settingsReadError.status === 403) {
          // Explicit denial: the session is not the Admin principal.
          revision.current++;
          setAdminAuthorization("denied");
          setSettings(null);
        } else if (revision.current !== started) return;
        // Any other failure is transient. Keep the last confirmed/denied
        // authority and the last readable policy; never infer Admin from it.
        setSettingsError(
          settingsReadError instanceof Error
            ? settingsReadError.message
            : "The Security & Trust settings could not be loaded.",
        );
      }
    },
    [clientRef, failSession, commitSettings],
  );

  const clearSettings = useCallback(() => {
    revision.current++;
    setSettings(null);
    setSettingsError(null);
    setAdminAuthorization("unknown");
  }, []);

  return {
    settings,
    settingsError,
    /** Authoritative Admin authority; consult this, never `session != null`. */
    adminAuthorization,
    commitSettings,
    loadSettings,
    clearSettings,
  };
}
