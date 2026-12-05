/**
 * The single Hub-wide Security & Trust policy.
 *
 * A transient read failure keeps the last successfully read value visible and
 * records why; a rejected token ends the session. A 403 clears the value
 * because the current tier cannot read it.
 */

import { useCallback, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { SecurityTrustSettings } from "../api/types";

export function useSecurityTrust({
  clientRef,
  failSession,
}: {
  readonly clientRef: RefObject<HubClient | null>;
  readonly failSession: (client: HubClient) => void;
}) {
  const [settings, setSettings] = useState<SecurityTrustSettings | null>(null);
  const [settingsError, setSettingsError] = useState<string | null>(null);

  const loadSettings = useCallback(
    async (client: HubClient): Promise<void> => {
      try {
        const stored = await client.getSecurityTrust();
        if (clientRef.current !== client) {
          return;
        }
        setSettings(stored);
        setSettingsError(null);
      } catch (settingsReadError) {
        if (clientRef.current !== client) {
          return;
        }
        if (settingsReadError instanceof HubApiError && settingsReadError.status === 401) {
          failSession(client);
          return;
        }
        if (settingsReadError instanceof HubApiError && settingsReadError.status === 403) {
          setSettings(null);
        }
        setSettingsError(
          settingsReadError instanceof Error
            ? settingsReadError.message
            : "The Security & Trust settings could not be loaded.",
        );
      }
    },
    [clientRef, failSession],
  );

  const clearSettings = useCallback(() => {
    setSettings(null);
    setSettingsError(null);
  }, []);

  return { settings, settingsError, setSettings, setSettingsError, loadSettings, clearSettings };
}
