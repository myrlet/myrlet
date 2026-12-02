/**
 * Workspace catalog for the authenticated Hub session.
 *
 * The catalog is Hub data: a Task references one Workspace and the Web UI uses the
 * display name and scope. It loads once the authenticated session is connected, reloads
 * after every reconnect/resync, and reloads whenever a `workspace.changed` hint
 * invalidates it; the event payload itself is never trusted. A read from a replaced
 * client is ignored.
 */

import { useCallback, useEffect, useRef, useState } from "react";

import { HubApiError } from "../api/client";
import type { HubClient } from "../api/client";
import type { Workspace } from "../api/types";

export interface WorkspacesState {
  /** The current catalog, or `null` before the first successful read. */
  readonly workspaces: Workspace[] | null;
  readonly error: string | null;
  readonly reload: () => Promise<void>;
}

interface UseWorkspacesOptions {
  readonly clientRef: { readonly current: HubClient | null };
  readonly viewGeneration: number;
  readonly failSession: (client: HubClient) => void;
  readonly revision: number;
  /** The Hub session is connected; loading follows the first connect and every resync. */
  readonly connected: boolean;
}

export function useWorkspaces({
  clientRef,
  viewGeneration,
  failSession,
  revision,
  connected,
}: UseWorkspacesOptions): WorkspacesState {
  const [workspaces, setWorkspaces] = useState<Workspace[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const readTokenRef = useRef(0);
  const connectedRef = useRef(false);

  const reload = useCallback(async (): Promise<void> => {
    const client = clientRef.current;
    if (!client) {
      return;
    }
    const token = ++readTokenRef.current;
    try {
      const response = await client.listWorkspaces();
      if (clientRef.current === client && readTokenRef.current === token) {
        setWorkspaces(response.workspaces);
        setError(null);
      }
    } catch (readError) {
      if (clientRef.current === client && readTokenRef.current === token) {
        if (readError instanceof HubApiError && readError.status === 401) {
          failSession(client);
          return;
        }
        setError(
          readError instanceof Error
            ? readError.message
            : "The Workspace catalog could not be loaded.",
        );
      }
    }
  }, [clientRef, failSession]);

  useEffect(() => {
    readTokenRef.current += 1;
    setWorkspaces(null);
    setError(null);
    connectedRef.current = false;
  }, [viewGeneration]);

  // The initial authenticated load and every later reconnect/resync read the catalog.
  useEffect(() => {
    if (!connected) {
      connectedRef.current = false;
      return;
    }
    if (connectedRef.current) {
      return;
    }
    connectedRef.current = true;
    void reload();
  }, [connected, reload]);

  const lastRevision = useRef(revision);
  useEffect(() => {
    if (lastRevision.current === revision) {
      return;
    }
    lastRevision.current = revision;
    void reload();
  }, [reload, revision]);

  return { workspaces, error, reload };
}
