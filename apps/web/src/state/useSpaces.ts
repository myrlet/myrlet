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
import type { CatalogSessionOptions } from "./useCatalogResource";

export interface SpacesState {
  /** The current catalog, or `null` before the first successful read. */
  readonly spaces: Space[] | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly reload: () => Promise<void>;
}

const loadSpaces = (client: HubClient): Promise<Space[]> =>
  client.listSpaces().then((response) => response.spaces);

export function useSpaces(options: CatalogSessionOptions): SpacesState {
  const {
    value: spaces,
    loading,
    error,
    reload,
  } = useCatalogResource({
    ...options,
    load: loadSpaces,
    errorFallback: "The Space catalog could not be loaded.",
  });
  return { spaces, loading, error, reload };
}
