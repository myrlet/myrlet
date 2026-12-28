import { useCallback, useEffect, useRef } from "react";
import type { HubNotificationAlert } from "../../model/hubNotifications";
import type { ToastAction, useToasts } from "../../state/useToasts";
import type { useWorkspaceNavigation } from "../../state/useWorkspaceNavigation";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";

export function useWorkspaceNotices({
  notificationAlerts, announcedNotifications, notify, inboxEnabled, openInbox, openTask,
}: {
  notificationAlerts: readonly HubNotificationAlert[];
  announcedNotifications?: Set<string>;
  notify: ReturnType<typeof useToasts>["notify"];
  inboxEnabled: boolean;
  openInbox: ReturnType<typeof useWorkspaceStore.getState>["openInbox"];
  openTask: ReturnType<typeof useWorkspaceNavigation>["open"];
}) {
  // Stream notifications are lightweight hints only: show an actionable Toast and
  // navigate to the owning panel, where the authoritative read remains the source of truth.
  const notificationAction = useCallback(
    (alert: HubNotificationAlert): ToastAction | undefined => {
      const target = alert.target;
      switch (target.kind) {
        case "task":
          return {
            label: "Open Task",
            onAction: () => openTask(target.taskId, "Topology"),
          };
        case "inbox":
          if (!inboxEnabled) return undefined;
          return {
            label: "Open Inbox",
            onAction: () => openInbox(target.taskId, target.messageId),
          };
        case "chat":
          return {
            label: "Open Space Chat",
            onAction: () => useWorkspaceStore.getState().openSource(
              "chat", target.messageId, target.spaceId, "",
            ),
          };
        case "workers":
          return {
            label: "Open Workers",
            onAction: () => useWorkspaceStore.getState().openWorkersWorkbench(target.workerId),
          };
      }
    },
    [inboxEnabled, openInbox, openTask],
  );
  const localAnnouncements = useRef(new Set<string>());
  useEffect(() => {
    const known = announcedNotifications ?? localAnnouncements.current;
    const currentIds = new Set(notificationAlerts.map((alert) => alert.id));
    for (const id of known) {
      if (!currentIds.has(id)) known.delete(id);
    }
    for (const alert of notificationAlerts) {
      if (known.has(alert.id)) continue;
      known.add(alert.id);
      notify(alert.message, alert.tone, notificationAction(alert), alert.id);
    }
  }, [announcedNotifications, notify, notificationAction, notificationAlerts]);

  return useCallback(
    (label: string, text: string) => {
      const clipboard: Clipboard | undefined = typeof navigator === "undefined" ? undefined : navigator.clipboard;
      if (!clipboard || typeof clipboard.writeText !== "function") {
        notify(`Could not copy ${label}`, "error");
        return;
      }
      void clipboard.writeText(text).then(
        () => notify(`Copied ${label}`),
        () => notify(`Could not copy ${label}`, "error"),
      );
    },
    [notify],
  );
}
