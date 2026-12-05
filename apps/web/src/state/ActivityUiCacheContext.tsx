/**
 * React binding for the Workspace-scoped Activity UI cache.
 *
 * Mounted by the authenticated Workspace, so the cache instance lives exactly
 * as long as that session's UI does. A new session gets a new provider and a
 * new cache. The only fallback is for isolated component renders outside a
 * Workspace (tests); it is not used by the application.
 */

import { createContext, useContext, useRef } from "react";
import type { ReactNode } from "react";

import { createActivityUiCache } from "./activityUiCache";
import type { ActivityUiCache } from "./activityUiCache";

const ActivityUiCacheContext = createContext<ActivityUiCache | null>(null);

/**
 * Fallback for isolated component renders (tests, Storybook). The real
 * Workspace always mounts the provider, so production state is Workspace-scoped
 * and released on unmount.
 */
let isolatedRenderCache: ActivityUiCache | null = null;

export function ActivityUiCacheProvider({ children }: { readonly children: ReactNode }) {
  const cacheRef = useRef<ActivityUiCache | null>(null);
  if (cacheRef.current === null) {
    cacheRef.current = createActivityUiCache();
  }
  return (
    <ActivityUiCacheContext.Provider value={cacheRef.current}>
      {children}
    </ActivityUiCacheContext.Provider>
  );
}

export function useActivityUiCache(): ActivityUiCache {
  const cache = useContext(ActivityUiCacheContext);
  if (cache !== null) {
    return cache;
  }
  if (isolatedRenderCache === null) {
    isolatedRenderCache = createActivityUiCache();
  }
  return isolatedRenderCache;
}
