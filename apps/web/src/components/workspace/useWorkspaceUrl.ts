import { useEffect, useRef, useState } from "react";
import { ALL_TASKS } from "../../model/taskSpaces";
import type { WorkspaceProjection } from "../../model/workspaceMode";
import type { WorkspaceHub } from "../../state/workspaceHub";
import type { useWorkspaceNavigation } from "../../state/useWorkspaceNavigation";
import { useWorkspaceStore, type SurfaceKind } from "../../state/useWorkspaceStore";

const SETTINGS_SECTIONS = [
  "spaces",
  "prompts",
  "roles",
  "schedules",
  "capabilities",
  "adminAccess",
  "webhooks",
] as const;
type SettingsSection = typeof SETTINGS_SECTIONS[number];
export const LAST_SPACE_KEY = "myrlet.lastSpace";
export const LAST_VIEW_KEY = "myrlet.lastView";

export function isSettingsSection(value: string | null): value is SettingsSection {
  return SETTINGS_SECTIONS.some(section => section === value);
}

type UrlActions = Pick<ReturnType<typeof useWorkspaceStore.getState>,
  "openOverlay" | "setLayoutMode" | "openInbox" | "closeSurface" | "clearSelection"
> & { changeSpace: (space: string) => void };

/** Hydrate before writing the URL. Popstate always uses the latest navigation actions. */
export function useWorkspaceUrl({
  tasks, navigation, projection, currentSpace, surface, activeMsgId, actions,
}: {
  tasks: WorkspaceHub["tasks"];
  navigation: ReturnType<typeof useWorkspaceNavigation>;
  projection: WorkspaceProjection;
  currentSpace: string | null;
  surface: SurfaceKind | undefined;
  activeMsgId: string | undefined;
  actions: UrlActions;
}) {
  const { reading } = navigation;
  const urlActionsRef = useRef(actions);
  urlActionsRef.current = actions;
  const [urlHydrated, setUrlHydrated] = useState(false);
  const pendingUrlTaskRef = useRef<string | null>(null);
  useEffect(() => {
    if (typeof window === "undefined") return;
    const applyUrl = (initial: boolean) => {
      try {
        const params = new URLSearchParams(window.location.search);
        const urlView = params.get("view");
        if (urlView === "topology" || urlView === "workers") {
          urlActionsRef.current.setLayoutMode(urlView);
        } else if (initial && window.location.search === "") {
          const savedView = window.localStorage.getItem(LAST_VIEW_KEY);
          if (savedView === "topology" || savedView === "workers") {
            urlActionsRef.current.setLayoutMode(savedView);
          }
        } else if (!initial) {
          urlActionsRef.current.setLayoutMode("topology");
        }
        const urlSpace = params.get("space");
        if (urlSpace) {
          urlActionsRef.current.changeSpace(urlSpace);
        } else if (initial && window.location.search === "") {
          const savedSpace = window.localStorage.getItem(LAST_SPACE_KEY);
          if (savedSpace) {
            urlActionsRef.current.changeSpace(savedSpace);
          }
        } else if (!initial) {
          urlActionsRef.current.changeSpace(ALL_TASKS);
        }
        const urlPanel = params.get("panel");
        const urlMsg = params.get("msg");
        if (urlPanel === "settings") {
          const section = params.get("section");
          urlActionsRef.current.openOverlay(isSettingsSection(section) ? section : "spaces");
        } else if (urlPanel === "chat") {
          if (urlMsg) {
            useWorkspaceStore.getState().openSource("chat", urlMsg, urlSpace ?? "", "");
          } else {
            urlActionsRef.current.openOverlay("chat");
          }
        } else if (urlPanel === "inbox") {
          if (urlMsg) {
            urlActionsRef.current.openInbox(undefined, urlMsg);
          } else {
            urlActionsRef.current.openOverlay("inbox");
          }
        } else if (urlPanel === "documents") {
          urlActionsRef.current.openOverlay("documents");
        } else if (urlPanel === "workers") {
          useWorkspaceStore.getState().openWorkersWorkbench();
        } else if (!initial) {
          urlActionsRef.current.closeSurface();
        }
        const urlTask = params.get("task");
        if (urlTask) {
          pendingUrlTaskRef.current = urlTask;
        } else if (!initial) {
          urlActionsRef.current.clearSelection();
        }
      } catch {
        // Ignore malformed URLs in restricted environments.
      }
    };
    applyUrl(true);
    setUrlHydrated(true);
    const onPopState = () => applyUrl(false);
    window.addEventListener("popstate", onPopState);
    return () => {
      window.removeEventListener("popstate", onPopState);
      setUrlHydrated(false);
    };
  }, []);

  useEffect(() => {
    const taskId = pendingUrlTaskRef.current;
    if (!taskId || tasks.length === 0) return;
    pendingUrlTaskRef.current = null;
    if (tasks.some((t) => t.id === taskId)) {
      navigation.open(taskId, projection === "workers" ? "By Worker" : "Topology");
    }
  }, [tasks, navigation, projection]);

  useEffect(() => {
    if (typeof window === "undefined" || !urlHydrated) return;
    try {
      const url = new URL(window.location.href);
      if (currentSpace && currentSpace !== ALL_TASKS) url.searchParams.set("space", currentSpace);
      else url.searchParams.delete("space");
      if (projection === "workers") url.searchParams.set("view", "workers");
      else url.searchParams.delete("view");
      // Do not rebind the outgoing reader's tab and round to a different task.
      // A deep link already naming the incoming task keeps its explicit scope.
      if (!reading || url.searchParams.get("task") !== reading.id) {
        url.searchParams.delete("tab");
        url.searchParams.delete("round");
      }
      if (reading) url.searchParams.set("task", reading.id);
      else url.searchParams.delete("task");
      if (surface && isSettingsSection(surface)) {
        url.searchParams.set("panel", "settings");
        url.searchParams.set("section", surface);
      } else if (surface && ["chat", "documents", "inbox", "workers"].includes(surface)) {
        url.searchParams.set("panel", surface);
        url.searchParams.delete("section");
      } else {
        url.searchParams.delete("panel");
        url.searchParams.delete("section");
      }
      if (activeMsgId) url.searchParams.set("msg", activeMsgId);
      else url.searchParams.delete("msg");
      const next = `${url.pathname}${url.search}${url.hash}`;
      const current = `${window.location.pathname}${window.location.search}${window.location.hash}`;
      if (next !== current) {
        window.history.replaceState(null, "", next);
      }
    } catch {
      // Ignore history errors in restricted environments.
    }
  }, [urlHydrated, currentSpace, projection, reading?.id, surface, activeMsgId]);
}
