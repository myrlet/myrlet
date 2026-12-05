/**
 * Read-only Prompts modal.
 *
 * The left rail separates the two loading models:
 *   - Base Prompts: one always-loaded prompt per Hub / Workspace / Worker scope.
 *   - Prompt Catalog: independent prompts loaded on demand.
 *
 * Selecting a scope previews its Base Prompt (or an explicit "not set" state);
 * selecting a catalog entry previews that reusable prompt.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { BookText, RefreshCw, Search, X } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { ContextBinding, PromptRecord, PromptSummary, WorkerRecord } from "../../api/types";
import { isAbortError } from "../../api/http";
import type { TaskWorkspaceSummary } from "../../model/taskWorkspaces";
import { workerLabel } from "../../model/workerPresence";
import { PromptPreview } from "./PromptPreview";
import { PromptScopeTree } from "./PromptScopeTree";
import type {
  PromptSelection,
  PromptWorkspaceScope,
  ScopeBindings,
} from "./PromptScopeTree";
import "./prompts-modal.css";

export interface PromptsModalProps {
  readonly clientRef: RefObject<HubClient | null>;
  readonly workspaces: readonly TaskWorkspaceSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly returnFocusRef?: RefObject<HTMLButtonElement | null>;
  readonly onClose: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

const EMPTY_BINDINGS: ScopeBindings = {
  hub: [],
  workspaces: new Map(),
  workers: new Map(),
};

export function PromptsModal({
  clientRef,
  workspaces,
  workers,
  returnFocusRef,
  onClose,
  onCopyText,
}: PromptsModalProps) {
  const [prompts, setPrompts] = useState<readonly PromptSummary[]>([]);
  const [bindings, setBindings] = useState<ScopeBindings>(EMPTY_BINDINGS);
  const [scopeWorkspaces, setScopeWorkspaces] = useState<readonly PromptWorkspaceScope[]>(
    () => workspaces.map((workspace) => ({ id: workspace.id })),
  );
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [selection, setSelection] = useState<PromptSelection | null>(null);
  const [detailCache, setDetailCache] = useState<ReadonlyMap<string, PromptRecord>>(
    () => new Map(),
  );
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [basePromptTexts, setBasePromptTexts] = useState<ReadonlySet<string>>(
    () => new Set(),
  );

  const closeRef = useRef<HTMLButtonElement | null>(null);

  const workerIds = useMemo(
    () => workers.map((worker) => worker.workerId),
    [workers],
  );

  const loadCatalogAndBindings = useCallback(
    async (signal?: AbortSignal) => {
      const client = clientRef.current;
      if (client === null) {
        setListLoading(false);
        return;
      }
      setListLoading(true);
      setListError(null);
      try {
        const readScope = (scope: string): Promise<ContextBinding | null> =>
          client.getBindings(scope, signal).catch((error: unknown) => {
            if (isAbortError(error)) throw error;
            return null;
          });

        const [catalog, hubBinding, workspaceList, workerBindings] = await Promise.all([
          client.listPrompts(signal),
          readScope("hub"),
          client.listWorkspaces(),
          Promise.all(workerIds.map(async (id) => [id, await readScope(`worker:${id}`)] as const)),
        ]);

        if (signal?.aborted) return;

        // Bindings must be read for every Hub Workspace, not just the ones with
        // loaded Tasks; otherwise a bound Base Prompt looks like an on-demand one.
        const workspaceScopes = workspaceList.workspaces
          .map((workspace) => ({ id: workspace.id }))
          .filter((workspace) => workspace.id.trim() !== "");
        const wsBindings = await Promise.all(
          workspaceScopes.map(async ({ id }) => [id, await readScope(`workspace:${id}`)] as const),
        );

        if (signal?.aborted) return;

        const wsMap = new Map<string, readonly string[]>();
        for (const [id, binding] of wsBindings) {
          wsMap.set(id, binding?.prompts ?? []);
        }
        const workerMap = new Map<string, readonly string[]>();
        for (const [id, binding] of workerBindings) {
          workerMap.set(id, binding?.prompts ?? []);
        }

        // The catalog must not repeat a Base Prompt. Prompt names differ even
        // when the text is identical, so compare the actual bodies and hide
        // any on-demand entry that a scope already loads automatically.
        const boundNames = new Set<string>([
          ...(hubBinding?.prompts ?? []),
          ...Array.from(wsMap.values()).flat(),
          ...Array.from(workerMap.values()).flat(),
        ]);
        const records = await Promise.all(
          catalog.prompts.map(async (summary) => {
            try {
              return await client.getPrompt(summary.name, signal);
            } catch (error: unknown) {
              if (isAbortError(error)) throw error;
              return null;
            }
          }),
        );
        if (signal?.aborted) return;

        const recordByName = new Map<string, PromptRecord>();
        for (const record of records) {
          if (record !== null) recordByName.set(record.name, record);
        }
        const baseTexts = new Set<string>();
        for (const name of boundNames) {
          const text = recordByName.get(name)?.text.trim();
          if (text !== undefined) baseTexts.add(text);
        }

        setDetailCache(recordByName);
        setBasePromptTexts(baseTexts);
        setScopeWorkspaces(workspaceScopes);
        setPrompts(catalog.prompts);
        setBindings({
          hub: hubBinding?.prompts ?? [],
          workspaces: wsMap,
          workers: workerMap,
        });
      } catch (error: unknown) {
        if (isAbortError(error)) return;
        setListError(
          error instanceof Error ? error.message : "Failed to load the prompt catalog.",
        );
      } finally {
        if (!signal?.aborted) {
          setListLoading(false);
        }
      }
    },
    [clientRef, workerIds],
  );

  useEffect(() => {
    const controller = new AbortController();
    void loadCatalogAndBindings(controller.signal);
    return () => controller.abort();
  }, [loadCatalogAndBindings]);

  // Pick a sensible first preview once the catalog and bindings arrive: prefer
  // the Hub Base Prompt, then a configured Workspace or Worker, then the catalog.
  useEffect(() => {
    if (selection !== null || listLoading || prompts.length === 0) return;
    const hubBase = bindings.hub[0];
    if (hubBase !== undefined) {
      setSelection({
        kind: "base",
        name: hubBase,
        scope: "hub",
        scopeLabel: "Hub",
        scopeKind: "hub",
      });
      return;
    }
    for (const workspace of scopeWorkspaces) {
      const base = bindings.workspaces.get(workspace.id)?.[0];
      if (base !== undefined) {
        setSelection({
          kind: "base",
          name: base,
          scope: `workspace:${workspace.id}`,
          scopeLabel: workspace.id,
          scopeKind: "workspace",
        });
        return;
      }
    }
    for (const worker of workers) {
      const base = bindings.workers.get(worker.workerId)?.[0];
      if (base !== undefined) {
        setSelection({
          kind: "base",
          name: base,
          scope: `worker:${worker.workerId}`,
          scopeLabel: workerLabel(worker),
          scopeKind: "worker",
        });
        return;
      }
    }
    setSelection({ kind: "catalog", name: prompts[0].name });
  }, [bindings, listLoading, prompts, scopeWorkspaces, selection, workers]);

  // Drop a stale selection after a refresh removed the prompt from the catalog.
  useEffect(() => {
    if (selection === null || selection.kind === "unset" || listLoading) return;
    if (prompts.length > 0 && !prompts.some((item) => item.name === selection.name)) {
      setSelection(null);
    }
  }, [listLoading, prompts, selection]);

  const selectedName =
    selection !== null && selection.kind !== "unset" ? selection.name : null;

  useEffect(() => {
    if (selectedName === null) return;
    if (detailCache.has(selectedName)) {
      setDetailError(null);
      setDetailLoading(false);
      return;
    }
    const client = clientRef.current;
    if (client === null) return;
    const controller = new AbortController();
    setDetailLoading(true);
    setDetailError(null);
    void client
      .getPrompt(selectedName, controller.signal)
      .then((record) => {
        if (controller.signal.aborted) return;
        setDetailCache((current) => {
          const next = new Map(current);
          next.set(record.name, record);
          return next;
        });
      })
      .catch((error: unknown) => {
        if (isAbortError(error)) return;
        setDetailError(
          error instanceof Error ? error.message : "Failed to read prompt content.",
        );
      })
      .finally(() => {
        if (!controller.signal.aborted) {
          setDetailLoading(false);
        }
      });
    return () => controller.abort();
  }, [clientRef, detailCache, selectedName]);

  useEffect(() => {
    closeRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      returnFocusRef?.current?.focus();
    };
  }, [onClose, returnFocusRef]);

  const summaryByName = useMemo(() => {
    const map = new Map<string, PromptSummary>();
    for (const item of prompts) map.set(item.name, item);
    return map;
  }, [prompts]);

  const boundSet = useMemo(() => {
    const set = new Set<string>();
    for (const name of bindings.hub) set.add(name);
    for (const list of bindings.workspaces.values()) {
      for (const name of list) set.add(name);
    }
    for (const list of bindings.workers.values()) {
      for (const name of list) set.add(name);
    }
    return set;
  }, [bindings]);

  const catalog = useMemo(
    () =>
      prompts.filter((item) => {
        if (boundSet.has(item.name)) return false;
        const text = detailCache.get(item.name)?.text.trim();
        return text === undefined || !basePromptTexts.has(text);
      }),
    [basePromptTexts, boundSet, detailCache, prompts],
  );

  const selectedScopes = useMemo(() => {
    if (selectedName === null) return [];
    const scopes: string[] = [];
    if (bindings.hub.includes(selectedName)) scopes.push("Hub");
    for (const workspace of scopeWorkspaces) {
      if ((bindings.workspaces.get(workspace.id) ?? []).includes(selectedName)) {
        scopes.push(`Workspace · ${workspace.id}`);
      }
    }
    for (const worker of workers) {
      if ((bindings.workers.get(worker.workerId) ?? []).includes(selectedName)) {
        scopes.push(`Worker · ${workerLabel(worker)}`);
      }
    }
    return scopes;
  }, [bindings, scopeWorkspaces, selectedName, workers]);

  const selectedSummary = selectedName === null ? null : (summaryByName.get(selectedName) ?? null);
  const selectedRecord = selectedName === null ? null : (detailCache.get(selectedName) ?? null);

  const handleRefresh = () => {
    setDetailCache(new Map());
    void loadCatalogAndBindings();
  };

  return (
    <div
      className="prompts-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <section
        className="prompts-modal"
        role="dialog"
        aria-modal="true"
        aria-label="Prompts"
      >
        <header className="prompts-modal-header">
          <div className="prompts-modal-title-group">
            <BookText size={15} strokeWidth={1.75} aria-hidden="true" />
            <h2 className="prompts-modal-title">Prompts</h2>
            <span className="prompts-modal-count tabular">{prompts.length}</span>
          </div>
          <div className="prompts-modal-actions">
            <button
              type="button"
              className="icon-button"
              onClick={handleRefresh}
              disabled={listLoading}
              aria-label="Refresh prompts"
              title="Refresh prompt catalog and bindings"
            >
              <RefreshCw size={14} strokeWidth={1.75} aria-hidden="true" />
            </button>
            <button
              ref={closeRef}
              type="button"
              className="icon-button"
              onClick={onClose}
              aria-label="Close prompts"
              title="Close (Esc)"
            >
              <X size={15} strokeWidth={1.75} aria-hidden="true" />
            </button>
          </div>
        </header>

        <div className="prompts-modal-body">
          <aside className="prompts-sidebar" aria-label="Prompt scopes">
            {prompts.length > 4 ? (
              <label className="prompts-search">
                <Search size={12} strokeWidth={1.75} aria-hidden="true" />
                <input
                  type="search"
                  className="prompts-search-input"
                  placeholder="Filter catalog…"
                  value={query}
                  onChange={(event) => setQuery(event.target.value)}
                />
              </label>
            ) : null}

            {listError ? (
              <p className="prompts-empty prompts-error" role="alert">
                {listError}
              </p>
            ) : listLoading && prompts.length === 0 ? (
              <p className="prompts-empty">Loading prompts…</p>
            ) : (
              <PromptScopeTree
                workspaces={scopeWorkspaces}
                workers={workers}
                bindings={bindings}
                catalog={catalog}
                query={query}
                selection={selection}
                onSelect={setSelection}
              />
            )}
          </aside>

          <PromptPreview
            selection={selection}
            listLoading={listLoading}
            name={selectedName}
            summary={selectedSummary}
            record={selectedRecord}
            scopes={selectedScopes}
            loading={detailLoading}
            error={detailError}
            onCopyText={onCopyText}
          />
        </div>
      </section>
    </div>
  );
}
