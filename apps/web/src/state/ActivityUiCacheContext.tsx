import { createContext, useContext, useState, type ReactNode } from "react";
import { createActivityUiCache } from "./activityUiCache";
import type { LoadedActivity } from "./activityRange";

// Both caches survive tab switches and are released with the authenticated workspace.
// Only useTaskActivity reads or writes the session-fenced server ranges.
function createCaches() {
  return { ui: createActivityUiCache(), ranges: new Map<string, LoadedActivity>() };
}
const ActivityContext = createContext<ReturnType<typeof createCaches> | null>(null);

export function ActivityUiCacheProvider({ children }: { readonly children: ReactNode }) {
  const [caches] = useState(createCaches);
  return <ActivityContext.Provider value={caches}>{children}</ActivityContext.Provider>;
}

export function useActivityUiCache() {
  const caches = useContext(ActivityContext);
  const [local] = useState(() => caches?.ui ?? createActivityUiCache());
  return caches?.ui ?? local;
}

export function useActivityRanges() {
  return useContext(ActivityContext)?.ranges;
}
