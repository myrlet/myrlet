/**
 * Space catalog for the authenticated Hub session.
 *
 * The catalog is Hub data: a Task references one Space and the Web UI uses the
 * display name and scope. It loads once the authenticated session is connected,
 * reloads after every reconnect/resync, and reloads whenever a `space.changed`
 * hint invalidates it; the event payload itself is never trusted. A read from a
 * replaced client is ignored.
 */

import type { HubClient } from "../api/client";
import type { Space } from "../api/types";
import { useCatalogResource } from "./useCatalogResource";

export interface SpacesState {
  /** The current catalog, or `null` before the first successful read. */
  readonly spaces: Space[] | null;
  readonly error: string | null;
  readonly reload: () => Promise<void>;
}

interface UseSpacesOptions {
  readonly clientRef: { readonly current: HubClient | null };
  readonly viewGeneration: number;
  readonly failSession: (client: HubClient) => void;
  readonly revision: number;
}

const loadSpaces = (client: HubClient): Promise<Space[]> =>
  client.listSpaces().then((response) => response.spaces);

export function useSpaces({
  clientRef,
  viewGeneration,
  failSession,
  revision,
}: UseSpacesOptions): SpacesState {
  const {
    value: spaces,
    error,
    reload,
  } = useCatalogResource({
    clientRef,
    viewGeneration,
    failSession,
    revision,
    load: loadSpaces,
    errorFallback: "The Space catalog could not be loaded.",
  });
  return { spaces, error, reload };
}
