import { useEffect, useMemo, useState } from "react";
import type { WorkspaceHub } from "../../state/workspaceHub";
import { useInbox } from "../../state/useInbox";
import { useWorkspaceNavigation } from "../../state/useWorkspaceNavigation";
import { useWorkspaceStore, type SurfaceKind } from "../../state/useWorkspaceStore";

/** Keep the originating reader alive while inspecting a linked Task or Worker. */
export function useWorkspaceReaders(hub: WorkspaceHub, viewingSlots: boolean, surface?: SurfaceKind) {
  const navigation = useWorkspaceNavigation(hub.selectTask);
  const { reading } = navigation;
  const fromWorkers = reading?.origin === "Workers";
  const [inspection, setInspection] = useState<typeof reading>(null);
  const inspectingTask = !!inspection && (reading === inspection || fromWorkers || surface === "workers");
  const fromInbox = reading?.origin === "Inbox" || (inspectingTask && inspection?.origin === "Inbox");
  const readOnly = useMemo(
    () => typeof document !== "undefined" && !!document.querySelector('meta[name="myrlet-read-only"][content="true"]'),
    [],
  );
  const canWrite = !readOnly && hub.adminAuthorization === "confirmed" && hub.connection === "connected";
  // Keep a directly linked message available behind a nested task dialog.
  const inboxTarget = useWorkspaceStore(s => s.surface?.kind === "inbox" ? s.surface : null)
    ?? (fromInbox ? reading?.inbox ?? inspection?.inbox : undefined);
  const inboxMessageId = inboxTarget?.messageId;
  const inboxEnabled = hub.adminAuthorization === "confirmed";
  const inboxOpen = surface === "inbox" || fromInbox;
  const chatOpen = surface === "chat";
  const inbox = useInbox(inboxEnabled ? hub.clientRef.current : null, hub.inboxRevision, inboxOpen, hub.failSession, inboxMessageId);
  const pendingCount = useMemo(
    () => Array.from(inbox.summaryByTask.values()).reduce((n, t) => n + t.pendingDecisionCount, 0) ||
      inbox.messages.filter(m => m.decision && !m.answer && !m.withdrawnAtMs).length,
    [inbox.summaryByTask, inbox.messages],
  );
  useEffect(() => {
    if (!inspectingTask) setInspection(null);
  }, [inspectingTask]);
  function closeWorkers() {
    if (!inspection) return closeSurface();
    setInspection(null);
    if (reading !== inspection) {
      // A slot opened another Task. Restore the original order and relation trail
      // and reread its authorized detail rather than caching its contents.
      useWorkspaceStore.getState().openTaskWorkbench(inspection);
      void hub.selectTask(inspection.id);
    }
  }
  const workersOpen = surface === "workers" || fromWorkers || inspectingTask;
  // Heartbeats have no SSE hint. Any newer Snapshot satisfies this read and
  // defers the next one by one sampling interval. The Hub handles tab resume.
  const metricsVisible = (inspectingTask && !fromWorkers) || surface === "workers" || ((!surface || chatOpen || surface === "documents" || surface === "inbox") && viewingSlots);
  const { connection, workers, lastSyncedAtMs, refreshSnapshot } = hub;
  const hasOnlineWorker = workers.some(w => w.online);
  useEffect(() => {
    if (!metricsVisible || connection !== "connected" || lastSyncedAtMs == null || !hasOnlineWorker) return;
    const timer = window.setTimeout(() => {
      if (!document.hidden) void refreshSnapshot();
    }, Math.max(0, 10_000 - (Date.now() - lastSyncedAtMs)));
    return () => window.clearTimeout(timer);
  }, [metricsVisible, connection, lastSyncedAtMs, hasOnlineWorker, refreshSnapshot]);
  const inspectSpace = useWorkspaceStore(s => s.surface?.kind === "workers" ? s.surface.spaceId : undefined);
  const closeSurface = useWorkspaceStore((s) => s.closeSurface);

  return {
    navigation, readOnly, canWrite, chatOpen, closeSurface,
    fromWorkers, fromInbox, inspectingTask, setInspection, workersOpen, inspectSpace, closeWorkers,
    inbox, inboxEnabled, inboxOpen, inboxTarget, inboxMessageId, pendingCount,
  };
}
