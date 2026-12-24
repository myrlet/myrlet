import { useCallback, useReducer } from "react";
import type { HubStreamEvent } from "../api/types";
import { notificationAlertFromEvent, type HubNotificationAlert } from "../model/hubNotifications";
import { eventTaskId } from "./activityEvents";

const MAX_NOTIFICATION_ALERTS = 20;

interface HubInvalidationState {
  readonly refreshRevision: number;
  readonly accessRevision: number;
  readonly archiveRevision: number;
  readonly workerRevision: number;
  readonly viewGeneration: number;
  readonly capabilityRevision: number;
  readonly spaceRevision: number;
  readonly inboxRevision: number;
  readonly notificationAlerts: readonly HubNotificationAlert[];
}

type InvalidationAction =
  | { readonly type: "reset" }
  | { readonly type: "refreshAll" }
  | { readonly type: "event"; readonly envelope: HubStreamEvent; readonly selectedTaskId: string | null };

const INITIAL: HubInvalidationState = {
  refreshRevision: 0,
  accessRevision: 0,
  archiveRevision: 0,
  workerRevision: 0,
  viewGeneration: 0,
  capabilityRevision: 0,
  spaceRevision: 0,
  inboxRevision: 0,
  notificationAlerts: [],
};

function reducer(state: HubInvalidationState, action: InvalidationAction): HubInvalidationState {
  switch (action.type) {
    case "reset":
      return {
        ...state,
        capabilityRevision: 0,
        spaceRevision: 0,
        inboxRevision: 0,
        notificationAlerts: [],
        viewGeneration: state.viewGeneration + 1,
      };
    case "refreshAll":
      return {
        ...state,
        refreshRevision: state.refreshRevision + 1,
        spaceRevision: state.spaceRevision + 1,
        capabilityRevision: state.capabilityRevision + 1,
      };
    case "event": {
      const { envelope, selectedTaskId } = action;
      const alert = notificationAlertFromEvent(envelope);
      let next = state;
      const bump = (patch: Partial<HubInvalidationState>) => {
        next = next === state ? { ...state, ...patch } : { ...next, ...patch };
      };
      if (alert) {
        bump({
          notificationAlerts: [...state.notificationAlerts.slice(-(MAX_NOTIFICATION_ALERTS - 1)), alert],
        });
      }
      if (envelope.kind.startsWith("worker.")) {
        bump({ workerRevision: state.workerRevision + 1 });
      }
      if (envelope.kind === "admin.credential_issued" || envelope.kind === "admin.credential_revoked") {
        bump({ accessRevision: state.accessRevision + 1 });
      }
      if (
        envelope.kind === "inbox.changed" ||
        envelope.kind === "inbox.attention_required" ||
        envelope.kind === "chat.owner_mentioned"
      ) {
        bump({ inboxRevision: state.inboxRevision + 1 });
        return next;
      }
      if (envelope.kind === "capability.changed") {
        bump({ capabilityRevision: state.capabilityRevision + 1 });
      }
      if (envelope.kind === "space.changed") {
        bump({ spaceRevision: state.spaceRevision + 1 });
      }
      if (envelope.kind === "task.archive" && eventTaskId(envelope) === selectedTaskId) {
        bump({ archiveRevision: state.archiveRevision + 1 });
      }
      return next;
    }
  }
}

/** Single atomic reducer for SSE invalidation counters and toast alert queue. */
export function useHubInvalidations() {
  const [state, dispatch] = useReducer(reducer, INITIAL);

  const resetInvalidations = useCallback(() => dispatch({ type: "reset" }), []);
  const bumpRefreshAll = useCallback(() => dispatch({ type: "refreshAll" }), []);
  const dispatchEvent = useCallback(
    (envelope: HubStreamEvent, selectedTaskId: string | null) =>
      dispatch({ type: "event", envelope, selectedTaskId }),
    [],
  );

  return { state, resetInvalidations, bumpRefreshAll, dispatchEvent };
}
