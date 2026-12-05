/**
 * Read-only Prompt Catalog modal organized by the three Hub binding scopes:
 *
 *   1. Hub (`hub`)
 *   2. Workspaces (`workspace:<id>`)
 *   3. Workers (`worker:<id>`)
 *   (+ Unbound catalog prompts when any exist outside loaded scopes)
 *
 * Clicking any prompt previews its Markdown or raw text on the right.
 */

import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import {
  BookText,
  ChevronRight,
  Copy,
  FileText,
  Folder,
  Globe,
  RefreshCw,
  Search,
  Server,
  X,
} from "lucide-react";

import type { HubClient } from "../../api/client";
import type { ContextBinding, PromptRecord, PromptSummary, WorkerRecord } from "../../api/types";
import { isAbortError } from "../../api/http";
import { formatRelativeTime } from "../../format";
import type { TaskWorkspaceSummary } from "../../model/taskWorkspaces";
import { workerLabel } from "../../model/workerPresence";
import "./prompts-modal.css";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

export interface PromptsModalProps {
  readonly clientRef: RefObject<HubClient | null>;
  readonly workspaces: readonly TaskWorkspaceSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly returnFocusRef?: RefObject<HTMLButtonElement | null>;
  readonly onClose: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

interface ScopeBindingsState {
  readonly hub: readonly string[];
  readonly workspaces: ReadonlyMap<string, readonly string[]>;
  readonly workers: ReadonlyMap<string, readonly string[]>;
}

const EMPTY_BINDINGS: ScopeBindingsState = {
  hub: [],
  workspaces: new Map(),
  workers: new Map(),
};

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  return `${(kib / 1024).toFixed(1)} MiB`;
}

export function PromptsModal({
  clientRef,
  workspaces,
  workers,
  returnFocusRef,
  onClose,
  onCopyText,
}: PromptsModalProps) {
  const [prompts, setPrompts] = useState<readonly PromptSummary[]>([]);
  const [bindings, setBindings] = useState<ScopeBindingsState>(EMPTY_BINDINGS);
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [selectedName, setSelectedName] = useState<string | null>(null);
  const [detailCache, setDetailCache] = useState<ReadonlyMap<string, PromptRecord>>(
    () => new Map(),
  );
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [viewMode, setViewMode] = useState<"preview" | "raw">("preview");

  const closeRef = useRef<HTMLButtonElement | null>(null);

  const workspaceIds = useMemo(
    () => workspaces.map((ws) => ws.id).filter((id) => id.trim() !== ""),
    [workspaces],
  );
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

        const [catalog, hubBinding, wsBindings, workerBindings] = await Promise.all([
          client.listPrompts(signal),
          readScope("hub"),
          Promise.all(workspaceIds.map(async (id) => [id, await readScope(`workspace:${id}`)] as const)),
          Promise.all(workerIds.map(async (id) => [id, await readScope(`worker:${id}`)] as const)),
        ]);

        if (signal?.aborted) return;

        const wsMap = new Map<string, readonly string[]>();
        for (const [id, binding] of wsBindings) {
          wsMap.set(id, binding?.prompts ?? []);
        }
        const workerMap = new Map<string, readonly string[]>();
        for (const [id, binding] of workerBindings) {
          workerMap.set(id, binding?.prompts ?? []);
        }

        const nextBindings: ScopeBindingsState = {
          hub: hubBinding?.prompts ?? [],
          workspaces: wsMap,
          workers: workerMap,
        };

        setPrompts(catalog.prompts);
        setBindings(nextBindings);
        setSelectedName((current) => {
          if (current !== null && catalog.prompts.some((item) => item.name === current)) {
            return current;
          }
          const firstBound =
            nextBindings.hub[0] ??
            Array.from(wsMap.values()).find((list) => list.length > 0)?.[0] ??
            Array.from(workerMap.values()).find((list) => list.length > 0)?.[0] ??
            catalog.prompts[0]?.name ??
            null;
          return firstBound;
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
    [clientRef, workerIds, workspaceIds],
  );

  useEffect(() => {
    const controller = new AbortController();
    void loadCatalogAndBindings(controller.signal);
    return () => controller.abort();
  }, [loadCatalogAndBindings]);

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

  const workerNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const worker of workers) map.set(worker.workerId, workerLabel(worker));
    return map;
  }, [workers]);

  const queryLower = query.trim().toLowerCase();
  const matchesQuery = useCallback(
    (name: string) => !queryLower || name.toLowerCase().includes(queryLower),
    [queryLower],
  );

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

  const unboundNames = useMemo(
    () => prompts.map((item) => item.name).filter((name) => !boundSet.has(name)),
    [boundSet, prompts],
  );

  const selectedScopes = useMemo(() => {
    if (selectedName === null) return [];
    const scopes: string[] = [];
    if (bindings.hub.includes(selectedName)) scopes.push("Hub");
    for (const [id, list] of bindings.workspaces) {
      if (list.includes(selectedName)) scopes.push(`workspace:${id}`);
    }
    for (const [id, list] of bindings.workers) {
      if (list.includes(selectedName)) scopes.push(`worker:${workerNameById.get(id) ?? id}`);
    }
    return scopes;
  }, [bindings, selectedName, workerNameById]);

  const selectedSummary = selectedName === null ? null : (summaryByName.get(selectedName) ?? null);
  const selectedRecord = selectedName === null ? null : (detailCache.get(selectedName) ?? null);

  const handleRefresh = () => {
    setDetailCache(new Map());
    void loadCatalogAndBindings();
  };

  const renderPromptLeaf = (name: string, keyPrefix: string) => {
    const summary = summaryByName.get(name);
    const active = name === selectedName;
    return (
      <li key={`${keyPrefix}:${name}`}>
        <button
          type="button"
          className="prompts-tree-leaf"
          data-active={active ? "true" : undefined}
          aria-current={active ? "true" : undefined}
          onClick={() => setSelectedName(name)}
          title={summary ? `${name} (${formatBytes(summary.byteLength)})` : name}
        >
          <FileText size={12} strokeWidth={1.75} className="prompts-leaf-icon" aria-hidden="true" />
          <span className="prompts-item-name mono truncate">{name}</span>
          {summary ? (
            <span className="prompts-leaf-size tabular">{formatBytes(summary.byteLength)}</span>
          ) : null}
        </button>
      </li>
    );
  };

  const hubItems = bindings.hub.filter(matchesQuery);
  const filteredUnbound = unboundNames.filter(matchesQuery);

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
        aria-label="Prompt catalog"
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
          <aside className="prompts-sidebar" aria-label="Prompt scope tree">
            {prompts.length > 4 ? (
              <label className="prompts-search">
                <Search size={12} strokeWidth={1.75} aria-hidden="true" />
                <input
                  type="search"
                  className="prompts-search-input"
                  placeholder="Filter prompts…"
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
              <nav className="prompts-tree" aria-label="Binding scopes">
                {/* 1. Hub (global top-level) */}
                <details className="prompts-tree-group" open>
                  <summary className="prompts-tree-section">
                    <ChevronRight size={12} className="prompts-tree-chevron" aria-hidden="true" />
                    <Globe size={12} strokeWidth={1.75} aria-hidden="true" />
                    <span className="prompts-tree-section-label">Hub</span>
                    <span className="prompts-tree-count tabular">{hubItems.length}</span>
                  </summary>
                  {hubItems.length > 0 ? (
                    <ul className="prompts-tree-list">
                      {hubItems.map((name) => renderPromptLeaf(name, "hub"))}
                    </ul>
                  ) : (
                    <p className="prompts-tree-none">No bound prompts</p>
                  )}
                </details>

                {/* 2. Workspaces */}
                <details className="prompts-tree-group" open>
                  <summary className="prompts-tree-section">
                    <ChevronRight size={12} className="prompts-tree-chevron" aria-hidden="true" />
                    <Folder size={12} strokeWidth={1.75} aria-hidden="true" />
                    <span className="prompts-tree-section-label">Workspaces</span>
                    <span className="prompts-tree-count tabular">{workspaceIds.length}</span>
                  </summary>
                  {workspaceIds.length === 0 ? (
                    <p className="prompts-tree-none">No workspaces</p>
                  ) : (
                    <div className="prompts-tree-subgroups">
                      {workspaceIds.map((wsId) => {
                        const items = (bindings.workspaces.get(wsId) ?? []).filter(matchesQuery);
                        return (
                          <details
                            key={wsId}
                            className="prompts-tree-subgroup"
                            open={items.length > 0}
                          >
                            <summary className="prompts-tree-subhead">
                              <ChevronRight
                                size={11}
                                className="prompts-tree-chevron"
                                aria-hidden="true"
                              />
                              <span className="truncate" title={wsId}>
                                {wsId}
                              </span>
                              <span className="prompts-tree-count tabular">{items.length}</span>
                            </summary>
                            {items.length > 0 ? (
                              <ul className="prompts-tree-list prompts-tree-list-nested">
                                {items.map((name) => renderPromptLeaf(name, `ws:${wsId}`))}
                              </ul>
                            ) : (
                              <p className="prompts-tree-none prompts-tree-none-nested">None</p>
                            )}
                          </details>
                        );
                      })}
                    </div>
                  )}
                </details>

                {/* 3. Workers */}
                <details className="prompts-tree-group" open>
                  <summary className="prompts-tree-section">
                    <ChevronRight size={12} className="prompts-tree-chevron" aria-hidden="true" />
                    <Server size={12} strokeWidth={1.75} aria-hidden="true" />
                    <span className="prompts-tree-section-label">Workers</span>
                    <span className="prompts-tree-count tabular">{workers.length}</span>
                  </summary>
                  {workers.length === 0 ? (
                    <p className="prompts-tree-none">No workers</p>
                  ) : (
                    <div className="prompts-tree-subgroups">
                      {workers.map((worker) => {
                        const label = workerLabel(worker);
                        const items = (bindings.workers.get(worker.workerId) ?? []).filter(
                          matchesQuery,
                        );
                        return (
                          <details
                            key={worker.workerId}
                            className="prompts-tree-subgroup"
                            open={items.length > 0}
                          >
                            <summary className="prompts-tree-subhead">
                              <ChevronRight
                                size={11}
                                className="prompts-tree-chevron"
                                aria-hidden="true"
                              />
                              <span className="truncate" title={`${label} (${worker.workerId})`}>
                                {label}
                              </span>
                              <span className="prompts-tree-count tabular">{items.length}</span>
                            </summary>
                            {items.length > 0 ? (
                              <ul className="prompts-tree-list prompts-tree-list-nested">
                                {items.map((name) =>
                                  renderPromptLeaf(name, `worker:${worker.workerId}`),
                                )}
                              </ul>
                            ) : (
                              <p className="prompts-tree-none prompts-tree-none-nested">None</p>
                            )}
                          </details>
                        );
                      })}
                    </div>
                  )}
                </details>

                {/* 4. Unbound catalog entries (so no prompt is ever hidden) */}
                {filteredUnbound.length > 0 ? (
                  <details className="prompts-tree-group" open>
                    <summary className="prompts-tree-section">
                      <ChevronRight size={12} className="prompts-tree-chevron" aria-hidden="true" />
                      <span className="prompts-tree-section-label">Unbound</span>
                      <span className="prompts-tree-count tabular">{filteredUnbound.length}</span>
                    </summary>
                    <ul className="prompts-tree-list">
                      {filteredUnbound.map((name) => renderPromptLeaf(name, "unbound"))}
                    </ul>
                  </details>
                ) : null}
              </nav>
            )}
          </aside>

          <main className="prompts-preview" aria-label="Prompt preview">
            {selectedName === null ? (
              <div className="prompts-preview-empty">
                {listLoading ? "Loading…" : "Select a prompt to preview."}
              </div>
            ) : (
              <>
                <div className="prompts-preview-head">
                  <div className="prompts-preview-identity">
                    <h3 className="prompts-preview-name mono">{selectedName}</h3>
                    <div className="prompts-preview-meta-row">
                      {selectedSummary ? (
                        <span className="prompts-preview-meta tabular">
                          {formatBytes(selectedSummary.byteLength)} · Updated{" "}
                          {formatRelativeTime(selectedSummary.updatedAtMs)}
                        </span>
                      ) : null}
                      {selectedScopes.length > 0 ? (
                        <span className="prompts-scope-tags">
                          {selectedScopes.map((scope) => (
                            <span key={scope} className="prompts-scope-tag">
                              {scope}
                            </span>
                          ))}
                        </span>
                      ) : (
                        <span className="prompts-scope-tag">Unbound</span>
                      )}
                    </div>
                  </div>
                  <div className="prompts-preview-tools">
                    <div className="prompts-view-switch" role="group" aria-label="View format">
                      <button
                        type="button"
                        className="prompts-view-btn"
                        data-active={viewMode === "preview" ? "true" : undefined}
                        onClick={() => setViewMode("preview")}
                      >
                        Preview
                      </button>
                      <button
                        type="button"
                        className="prompts-view-btn"
                        data-active={viewMode === "raw" ? "true" : undefined}
                        onClick={() => setViewMode("raw")}
                      >
                        Raw
                      </button>
                    </div>
                    {selectedRecord !== null ? (
                      <button
                        type="button"
                        className="prompts-copy-btn"
                        onClick={() =>
                          onCopyText(`Prompt ${selectedRecord.name}`, selectedRecord.text)
                        }
                        title="Copy prompt text"
                      >
                        <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
                        <span>Copy</span>
                      </button>
                    ) : null}
                  </div>
                </div>

                <div className="prompts-preview-content">
                  {detailError ? (
                    <p className="prompts-empty prompts-error" role="alert">
                      {detailError}
                    </p>
                  ) : detailLoading || selectedRecord === null ? (
                    <p className="prompts-empty">Loading prompt…</p>
                  ) : viewMode === "raw" ? (
                    <pre className="prompts-raw-text">{selectedRecord.text}</pre>
                  ) : (
                    <Suspense
                      fallback={<pre className="prompts-raw-text">{selectedRecord.text}</pre>}
                    >
                      <ResultMarkdown markdown={selectedRecord.text} />
                    </Suspense>
                  )}
                </div>
              </>
            )}
          </main>
        </div>
      </section>
    </div>
  );
}
