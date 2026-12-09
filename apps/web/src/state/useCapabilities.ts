/**
 * Admin-managed capability list for the authenticated Hub session.
 *
 * The list is Hub data that an Admin edits; a Task may require a listed name and a
 * Worker may report one. A removal the Hub refuses because an unfinished Task still
 * requires the name surfaces as a `409`, which the caller words explicitly. The list is
 * reloaded after every successful change and whenever the session's capability list is
 * invalidated (`capability.changed`), never trusted from an event payload.
 */

import { useCallback } from "react";

import { HubApiError } from "../api/http";
import type { HubClient } from "../api/client";
import type {
  Capability,
  CreateCapabilityRequest,
  RemoveCapabilityResponse,
} from "../api/types";
import { useCatalogResource } from "./useCatalogResource";

export interface CapabilitiesState {
  /** The current list, or `null` before the first successful read. */
  readonly capabilities: Capability[] | null;
  readonly loading: boolean;
  readonly error: string | null;
  /** Re-read the list; failures leave the last list in place. */
  readonly reload: () => Promise<void>;
  /** Add one capability; a duplicate name is reported to the caller. */
  readonly create: (request: CreateCapabilityRequest) => Promise<Capability>;
  /** Remove one capability; a `409` says an unfinished Task still requires it. */
  readonly remove: (name: string) => Promise<RemoveCapabilityResponse>;
}

interface UseCapabilitiesOptions {
  /** The live session client, or `null` while no Hub session exists. */
  readonly clientRef: { readonly current: HubClient | null };
  /** Bumped whenever session view data is cleared; drops the list. */
  readonly viewGeneration: number;
  /** Clear the session when a command proves its token was rejected. */
  readonly failSession: (client: HubClient) => void;
  /** Bumped to request a background re-read (e.g. a `capability.changed` hint). */
  readonly revision: number;
}

const loadCapabilities = (client: HubClient): Promise<Capability[]> =>
  client.listCapabilities().then((response) => response.capabilities);

export function useCapabilities({
  clientRef,
  viewGeneration,
  failSession,
  revision,
}: UseCapabilitiesOptions): CapabilitiesState {
  const {
    value: capabilities,
    loading,
    error,
    reload,
  } = useCatalogResource({
    clientRef,
    viewGeneration,
    failSession,
    revision,
    load: loadCapabilities,
    errorFallback: "The capability list could not be loaded.",
  });

  const create = useCallback(
    async (request: CreateCapabilityRequest): Promise<Capability> => {
      const client = clientRef.current;
      if (!client) {
        throw new Error("Not connected to a Myrlet Hub.");
      }
      try {
        const response = await client.createCapability(request);
        await reload();
        return response.capability;
      } catch (createError) {
        if (createError instanceof HubApiError && createError.status === 401) {
          failSession(client);
        }
        throw createError;
      }
    },
    [clientRef, failSession, reload],
  );

  const remove = useCallback(
    async (name: string): Promise<RemoveCapabilityResponse> => {
      const client = clientRef.current;
      if (!client) {
        throw new Error("Not connected to a Myrlet Hub.");
      }
      try {
        const response = await client.deleteCapability(name);
        await reload();
        return response;
      } catch (removeError) {
        if (removeError instanceof HubApiError && removeError.status === 401) {
          failSession(client);
        }
        throw removeError;
      }
    },
    [clientRef, failSession, reload],
  );

  return { capabilities, loading, error, reload, create, remove };
}
