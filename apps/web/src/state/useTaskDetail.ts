/**
 * Selected Task detail for the Myrlet Web UI.
 *
 * There is one canonical read path: the authoritative Task record
 * (`GET /v1/tasks/{id}`) and then its root's bounded descendants
 * (`descendants`, depth 5, limit 200). A truncated walk is supplemented
 * with direct child summaries, without fetching each detail individually.
 *
 * Every read carries the selection token and the session client it ran on, so a
 * response for an abandoned selection or a replaced Hub session can never
 * commit. A foreground read owns `detailLoading` and records its failure; a
 * background refresh never touches the spinner and stays silent on transient
 * failures, keeping the last known detail.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import type { RefObject } from "react";

import { HubApiError, isAbortError } from "../api/http";
import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord, TaskTreeResponse } from "../api/types";

interface UseTaskDetailOptions {
  /** The current session client; `null` while no Hub session exists. */
  readonly clientRef: RefObject<HubClient | null>;
  /** Whether the Hub session connection is currently live. */
  readonly hubConnected?: boolean;
  /** Report an auth failure together with the session that produced it. */
  readonly onAuthFailure: (client: HubClient) => void;
}

export function useTaskDetail(options: UseTaskDetailOptions) {
  const { clientRef, hubConnected = true, onAuthFailure } = options;

  const [selectedTask, setSelectedTask] = useState<TaskRecord | null>(null);
  const [selectedTree, setSelectedTree] = useState<
    (TaskTreeResponse & { childSummaries?: SnapshotTaskSummary[] }) | null
  >(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);

  const selectedIdRef = useRef<string | null>(null);
  const selectTokenRef = useRef(0);
  /** Start order of every Task read, so an older response cannot overwrite a newer one. */
  const readSeqRef = useRef(0);
  /** Highest read start order that has committed; older responses are discarded. */
  const committedSeqRef = useRef(0);
  /** Aborts the previous detail read when a newer one supersedes it. */
  const abortRef = useRef<AbortController | null>(null);
  /** The selected Task whose Tree is currently committed. */
  const treeLoadedForRef = useRef<string | null>(null);
  /** The in-flight full read (record + Tree), so a detail-only refresh cannot cancel it. */
  const fullReadRef = useRef<AbortController | null>(null);
  /** A detail-only invalidation arrived during a full read; run it afterwards. */
  const pendingDetailRef = useRef(false);
  /** Latest `loadDetail`, so the full read's completion can run a trailing read. */
  const loadDetailRef = useRef<(mode: "foreground" | "background", includeTree?: boolean) => Promise<void>>(
    async () => undefined,
  );
  /** Whether the current `detailError` came from a transport/network failure. */
  const transportErrorRef = useRef(false);
  /** Previous connection state, to detect offline -> connected transitions. */
  const prevConnectedRef = useRef(hubConnected);

  const resetDetail = useCallback(() => {
    abortRef.current?.abort();
    abortRef.current = null;
    fullReadRef.current = null;
    pendingDetailRef.current = false;
    treeLoadedForRef.current = null;
    selectedIdRef.current = null;
    transportErrorRef.current = false;
    selectTokenRef.current += 1;
    setSelectedTask(null);
    setSelectedTree(null);
    setDetailLoading(false);
    setDetailError(null);
  }, []);

  const loadDetail = useCallback(
    async (mode: "foreground" | "background", includeTree = true): Promise<void> => {
      const client = clientRef.current;
      const taskId = selectedIdRef.current;
      if (!client || taskId === null) return;

      const foreground = mode === "foreground";
      const treeMissing = treeLoadedForRef.current !== taskId;
      const fullInFlight = fullReadRef.current;

      // A background detail-only invalidation must not cancel a full read that
      // is producing the Tree. Record it and let that read finish first; its
      // completion runs one trailing detail-only read.
      if (!foreground && !includeTree && fullInFlight !== null) {
        pendingDetailRef.current = true;
        return;
      }

      // A selected Task without a committed Tree needs one: escalate a
      // detail-only request rather than leave relationships unavailable.
      const includeTreeNow = includeTree || treeMissing;

      // A newer read supersedes the previous one; its network work is aborted
      // instead of being allowed to finish against stale state.
      abortRef.current?.abort();
      const controller = new AbortController();
      abortRef.current = controller;
      fullReadRef.current = includeTreeNow ? controller : null;
      if (foreground) {
        // An explicit read owns the selection state; drop a deferred detail
        // refresh for the previous state.
        pendingDetailRef.current = false;
      }

      // A background refresh observes the selection. Only an explicit read
      // starts a new generation and owns the loading indicator.
      const requestToken = foreground ? ++selectTokenRef.current : selectTokenRef.current;
      const readSeq = ++readSeqRef.current;
      const isCurrent = () =>
        clientRef.current === client && selectTokenRef.current === requestToken;
      /** This response is for the live selection and no newer read has committed. */
      const canCommit = () => isCurrent() && readSeq >= committedSeqRef.current;
      if (foreground) {
        setDetailError(null);
        setDetailLoading(true);
      }
      try {
        const read = await client.getTask(taskId, controller.signal);
        if (!canCommit()) {
          return;
        }
        // Admin always reads the full record; a summary-only response is not selectable.
        const task = "task" in read ? read.task : null;
        if (task === null) {
          throw new HubApiError(404, "NotFound", "this Task is not readable in full");
        }
        committedSeqRef.current = readSeq;
        setSelectedTask(task);
        transportErrorRef.current = false;
        setDetailError(null);
        // An invalidation that cannot change hierarchy only needs the record,
        // and only when a Tree for this selection is already committed.
        if (!includeTreeNow) {
          return;
        }

        // Root-scoped descendants give the Context Mini-Tree the parent,
        // siblings, the current Task, and its children in one read.
        //
        // While this Tree read is in flight the committed marker is cleared: if
        // the read fails, the previously displayed Tree stays on screen, but the
        // next detail-only invalidation sees the Tree as missing and escalates to
        // a full read instead of skipping it forever.
        treeLoadedForRef.current = null;
        const tree = await client.getTaskTree(
          task.rootTaskId,
          "descendants",
          5,
          200,
          controller.signal,
        );
        if (!canCommit()) {
          return;
        }
        committedSeqRef.current = readSeq;
        if (tree.truncated) {
          // Preserve the tree's truncation notice. A direct child page can fill
          // the visible relations even if the root walk stopped before this branch.
          const children = await client.readTaskSummaries(task.id, controller.signal);
          if (!canCommit()) return;
          setSelectedTree({ ...tree, childSummaries: children.tasks });
        } else {
          setSelectedTree(tree);
        }
        treeLoadedForRef.current = taskId;
        setDetailError(null);
      } catch (loadError) {
        // A superseded read that was aborted must not surface as a failure.
        if (isAbortError(loadError)) {
          return;
        }
        if (!isCurrent()) {
          return;
        }
        if (loadError instanceof HubApiError && loadError.status === 401) {
          // A rejected token ends the session; drop this detail either way so a
          // background refresh cannot leave stale detail after signing out.
          resetDetail();
          onAuthFailure(client);
          return;
        }
        // A slower, older read must not replace newer detail with its failure.
        if (!canCommit()) {
          return;
        }
        if (loadError instanceof HubApiError && loadError.status === 404) {
          resetDetail();
          // Drop any previously visible record, but keep the reference that
          // the workbench's Retry action must read if access is restored.
          selectedIdRef.current = taskId;
          setDetailError("This task is missing or you no longer have access.");
          return;
        }
        // A foreground failure is stated in the panel with the last known
        // detail left in place; a background one is transient and stays silent.
        if (foreground) {
          transportErrorRef.current =
            !(loadError instanceof HubApiError) || loadError.status === 0;
          setDetailError(
            loadError instanceof Error ? loadError.message : "The Task could not be loaded.",
          );
        }
      } finally {
        // Only the live full read may release the slot and run a trailing
        // detail refresh; an aborted older read has already been superseded.
        if (includeTreeNow && fullReadRef.current === controller) {
          fullReadRef.current = null;
          if (pendingDetailRef.current) {
            pendingDetailRef.current = false;
            if (isCurrent()) {
              void loadDetailRef.current("background", false);
            }
          }
        }
        if (foreground && isCurrent()) {
          setDetailLoading(false);
        }
      }
    },
    [clientRef, onAuthFailure, resetDetail],
  );

  useEffect(() => {
    loadDetailRef.current = loadDetail;
  }, [loadDetail]);

  const selectTask = useCallback(
    async (taskId: string | null): Promise<void> => {
      if (taskId === null) {
        resetDetail();
        return;
      }

      selectedIdRef.current = taskId;
      treeLoadedForRef.current = null;
      pendingDetailRef.current = false;
      setSelectedTask((current) => (current !== null && current.id === taskId ? current : null));
      setSelectedTree(null);
      setDetailError(null);
      await loadDetail("foreground");
    },
    [loadDetail, resetDetail],
  );

  const retrySelected = useCallback(async (): Promise<void> => {
    setDetailError(null);
    await loadDetail("foreground");
  }, [loadDetail]);
  const refreshSelected = useCallback(
    (includeTree = true) => loadDetail("background", includeTree),
    [loadDetail],
  );
  const clearDetailError = useCallback(() => {
    transportErrorRef.current = false;
    setDetailError(null);
  }, []);

  useEffect(() => {
    const wasConnected = prevConnectedRef.current;
    prevConnectedRef.current = hubConnected;
    if (!wasConnected && hubConnected && transportErrorRef.current && selectedIdRef.current !== null) {
      transportErrorRef.current = false;
      void loadDetailRef.current("foreground");
    }
  }, [hubConnected]);

  useEffect(() => {
    const handleOnline = () => {
      if (transportErrorRef.current && selectedIdRef.current !== null) {
        transportErrorRef.current = false;
        void loadDetailRef.current("foreground");
      }
    };
    window.addEventListener("online", handleOnline);
    return () => window.removeEventListener("online", handleOnline);
  }, []);

  useEffect(
    () => () => {
      // Fence and abort every in-flight read on unmount.
      abortRef.current?.abort();
      abortRef.current = null;
      fullReadRef.current = null;
      pendingDetailRef.current = false;
      treeLoadedForRef.current = null;
      selectedIdRef.current = null;
      selectTokenRef.current += 1;
    },
    [],
  );

  return {
    /** Request target for invalidation and retry. Canvas navigation lives in the workspace. */
    selectedIdRef,
    selectedTask,
    selectedTree,
    detailLoading,
    detailError,
    selectTask,
    retrySelected,
    clearDetailError,
    refreshSelected,
    resetDetail,
  };
}
