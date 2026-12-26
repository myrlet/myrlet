/**
 * Shared load lifecycle for a Hub catalog read.
 *
 * The capability list and the Space catalog both load after the session is
 * available, ignore a response from a replaced client, drop their data when the
 * session view is cleared, and re-read on a revision bump. Only the loaded shape
 * and the fallback error text differ.
 */

import { useCallback, useEffect, useRef, useState } from "react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";

export interface CatalogResource<T> {
  /** The current value, or `null` before the first successful read. */
  readonly value: T | null;
  /** True while a read is in flight. */
  readonly loading: boolean;
  readonly error: string | null;
  /** Re-read the resource; failures leave the last value in place. */
  readonly reload: () => Promise<void>;
}

export interface CatalogSessionOptions {
  /** The live session client, or `null` while no Hub session exists. */
  readonly clientRef: { readonly current: HubClient | null };
  /** Bumped whenever session view data is cleared; drops the value. */
  readonly viewGeneration: number;
  /** Clear the session when a request proves its credential was rejected. */
  readonly failSession: (client: HubClient) => void;
  /** Bumped to request a background re-read. */
  readonly revision: number;
}

interface UseCatalogResourceOptions<T> extends CatalogSessionOptions {
  readonly load: (client: HubClient) => Promise<T>;
  readonly errorFallback: string;
}

export function useCatalogResource<T>({
  clientRef,
  viewGeneration,
  failSession,
  revision,
  load,
  errorFallback,
}: UseCatalogResourceOptions<T>): CatalogResource<T> {
  const [value, setValue] = useState<T | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef<{ client: HubClient; again: boolean } | null>(null);

  const reload = useCallback(async (): Promise<void> => {
    const client = clientRef.current;
    if (!client) return;
    if (inFlight.current?.client === client) {
      inFlight.current.again = true;
      return;
    }
    const read = { client, again: false };
    inFlight.current = read;
    setLoading(true);
    do {
      read.again = false;
      try {
        const next = await load(client);
        if (clientRef.current !== client || inFlight.current !== read) return;
        setValue(next);
        setError(null);
      } catch (error) {
        if (clientRef.current !== client || inFlight.current !== read) return;
        if (error instanceof HubApiError && error.status === 401) {
          failSession(client);
          return;
        }
        setError(error instanceof Error ? error.message : errorFallback);
      }
    } while (read.again);
    inFlight.current = null;
    setLoading(false);
  }, [clientRef, errorFallback, failSession, load]);

  useEffect(() => {
    inFlight.current = null;
    setValue(null);
    setLoading(false);
    setError(null);
  }, [viewGeneration]);

  // A revision bump re-reads the resource; the event payload is never trusted.
  const lastRevision = useRef(revision);
  useEffect(() => {
    if (lastRevision.current === revision) {
      return;
    }
    lastRevision.current = revision;
    void reload();
  }, [reload, revision]);

  return { value, loading, error, reload };
}
