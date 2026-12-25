import "./prompts-modal.css";
/**
 * Scoped Prompts modal.
 *
 * There are exactly three automatic Prompt scopes — one Hub Prompt (`myrlet`),
 * one Prompt per Space (`space:<id>`), and one Prompt per Worker
 * (`worker:<id>`) — and each holds at most one Markdown Prompt. Independent
 * named Prompts are managed through the CLI/API and are intentionally not part
 * of this scoped editor. The left rail lists every scope with a Configured /
 * Not set state; the right pane previews the selected Prompt and manages it
 * with create, edit, and delete.
 *
 * The Web UI is Admin-only, so every write is allowed here. The Hub stays the
 * only authority: a save or delete is one request, then the scope's detail is
 * re-read rather than edited locally.
 */

import { Button } from "../../shared/ui/Button";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { BookText } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { PromptRecord, PromptSummary, WorkerRecord } from "../../api/types";
import { describeHubError } from "../../api/errors";
import { HubApiError, isAbortError } from "../../api/http";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { PromptPreview } from "./PromptPreview";
import { PromptScopeTree } from "./PromptScopeTree";
import type { PromptSelection, ScopeTarget } from "./PromptScopeTree";
import { MasterDetail } from "../../shared/ui/PanelLayout";
import { SettingsDialog } from "../../shared/ui/SettingsDialog";
import { useInlineConfirmation } from "../../shared/ui/useInlineConfirmation";

export interface PromptsModalProps {
  readonly refreshRevision?: number;
  readonly clientRef: RefObject<HubClient | null>;
  readonly spaces: readonly TaskSpaceSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly canManage?: boolean;
  readonly returnFocusRef?: RefObject<HTMLButtonElement | null>;
  readonly onClose: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

/** The Hub Prompt ID is always `hub`; Space and Worker IDs are derived. */
function hubTarget(): ScopeTarget {
  return { id: "hub", kind: "hub", label: "Hub", promptName: "myrlet" };
}

export function PromptsModal({
  refreshRevision,
  clientRef,
  spaces,
  workers,
  canManage = true,
  returnFocusRef,
  onClose,
  onCopyText,
}: PromptsModalProps) {
  /** Configured Prompts by Prompt ID (metadata only). */
  const [summaries, setSummaries] = useState<ReadonlyMap<string, PromptSummary>>(
    () => new Map(),
  );
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);

  const [selection, setSelectionState] = useState<PromptSelection | null>(null);
  /** Mirrors `selection` for async write handlers, which resolve after a nav. */
  const selectionRef = useRef<PromptSelection | null>(null);
  /** In-memory unsaved drafts keyed by Prompt ID; never persisted to Web Storage. */
  const [drafts, setDrafts] = useState<ReadonlyMap<string, string>>(() => new Map());
  /** Inline guard shown when closing the modal with unsaved drafts. */
  const {
    value: pendingDiscardClose,
    cancelRef: keepEditingRef,
    open: openDiscardConfirm,
    cancel: cancelDiscardConfirm,
    close: closeDiscardConfirm,
    onKeyDown: discardConfirmKeyDown,
  } = useInlineConfirmation<true>();
  const confirmDiscardClose = pendingDiscardClose !== null;

  const setSelection = useCallback((next: PromptSelection | null): void => {
    // Re-selecting the current scope is not a new selection: it must not reload the
    // record (and reset an open editor) underneath the operator. Refresh reloads.
    if (next !== null && selectionRef.current?.id === next.id) return;
    selectionRef.current = next;
    setSelectionState(next);
  }, []);

  const setDraftForScope = useCallback((scopeId: string, text: string | null): void => {
    setDrafts((current) => {
      if (text === null) {
        if (!current.has(scopeId)) return current;
        const next = new Map(current);
        next.delete(scopeId);
        return next;
      }
      if (current.get(scopeId) === text) return current;
      const next = new Map(current);
      next.set(scopeId, text);
      return next;
    });
  }, []);

  const draftsSizeRef = useRef(0);
  draftsSizeRef.current = drafts.size;

  const requestClose = useCallback((): void => {
    if (draftsSizeRef.current > 0) {
      const active = document.activeElement;
      const trigger = active instanceof HTMLElement && active !== document.body ? active : closeRef.current;
      openDiscardConfirm(true, trigger);
      return;
    }
    onClose();
  }, [onClose, openDiscardConfirm]);

  /** Full Prompt text for the selected scope; `null` when the scope is unset. */
  const [record, setRecord] = useState<PromptRecord | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [effectiveOpen, setEffectiveOpen] = useState(false);
  const [effectiveLoading, setEffectiveLoading] = useState(false);
  const [effectiveParts, setEffectiveParts] = useState<readonly { label: string; promptName: string; text: string }[] | null>(null);

  /** Prompt IDs with a save or delete in flight; navigation stays open. */
  const [pendingWrites, setPendingWrites] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  /** Synchronous mirror of `pendingWrites`: one write per scope at a time. */
  const pendingWritesRef = useRef<Set<string>>(new Set());
  /** Action errors are tied to the scope that produced them. */
  const [actionError, setActionError] = useState<{
    readonly id: string;
    readonly message: string;
  } | null>(null);

  const closeRef = useRef<HTMLButtonElement | null>(null);
  /** Incremented on every write so a stale detail read cannot overwrite it. */
  const detailTokenRef = useRef(0);

  const selectedId = selection?.id ?? null;
  const saving = selectedId !== null && pendingWrites.has(selectedId);

  /** Claim the scope's single write slot; `false` while another write is in flight. */
  const beginWrite = useCallback((id: string): boolean => {
    if (pendingWritesRef.current.has(id)) return false;
    pendingWritesRef.current.add(id);
    setPendingWrites((current) => {
      if (current.has(id)) return current;
      const next = new Set(current);
      next.add(id);
      return next;
    });
    return true;
  }, []);

  const endWrite = useCallback((id: string): void => {
    pendingWritesRef.current.delete(id);
    setPendingWrites((current) => {
      if (!current.has(id)) return current;
      const next = new Set(current);
      next.delete(id);
      return next;
    });
  }, []);

  const loadList = useCallback(
    async (signal?: AbortSignal): Promise<void> => {
      const client = clientRef.current;
      if (client === null) {
        setListLoading(false);
        return;
      }
      setListLoading(true);
      setListError(null);
      try {
        const response = await client.listPrompts(signal);
        if (signal?.aborted) return;
        const next = new Map<string, PromptSummary>();
        for (const summary of response.prompts) {
          next.set(summary.id, summary);
        }
        setSummaries(next);
      } catch (error: unknown) {
        if (isAbortError(error)) return;
        setListError(
          describeHubError(error, "Failed to load the Prompts."),
        );
      } finally {
        if (!signal?.aborted) {
          setListLoading(false);
        }
      }
    },
    [clientRef],
  );

  const loadDetail = useCallback(
    async (target: ScopeTarget, signal?: AbortSignal): Promise<void> => {
      const client = clientRef.current;
      if (client === null) {
        return;
      }
      const token = ++detailTokenRef.current;
      setDetailLoading(true);
      setDetailError(null);
      try {
        const next = await client.getPrompt(target.id, signal);
        if (signal?.aborted || detailTokenRef.current !== token) return;
        setRecord(next);
      } catch (error: unknown) {
        if (isAbortError(error) || detailTokenRef.current !== token) return;
        // A 404 means the scope simply has no Prompt; anything else is an error.
        if (error instanceof HubApiError && error.status === 404) {
          setRecord(null);
        } else {
          setRecord(null);
          setDetailError(describeHubError(error, "Failed to read the Prompt."));
        }
      } finally {
        if (!signal?.aborted && detailTokenRef.current === token) {
          setDetailLoading(false);
        }
      }
    },
    [clientRef],
  );

  // Refresh the catalog on open and when the live subscription recovers.
  useEffect(() => {
    const controller = new AbortController();
    void loadList(controller.signal);
    return () => controller.abort();
  }, [loadList, refreshRevision]);

  // Default selection: the Hub scope.
  useEffect(() => {
    if (selection === null) {
      setSelection(hubTarget());
    }
  }, [selection, setSelection]);

  // Drop a selection whose Space, Worker, or named Prompt disappeared from the catalog.
  useEffect(() => {
    if (selection === null) return;
    if (selection.kind === "hub") return;
    if (selection.kind === "named") {
      if (!listLoading && !summaries.has(selection.id) && !pendingWrites.has(selection.id)) {
        setSelection(hubTarget());
      }
      return;
    }
    if (selection.kind === "space") {
      const id = selection.id.slice("space:".length);
      if (!spaces.some((space) => space.id === id)) setSelection(hubTarget());
      return;
    }
    const id = selection.id.slice("worker:".length);
    if (!workers.some((worker) => worker.workerId === id)) setSelection(hubTarget());
  }, [selection, setSelection, spaces, workers, listLoading, summaries, pendingWrites]);

  // Selection changes clear the previous record. A refresh keeps the mounted
  // editor and its draft intact while reading the latest detail.
  const lastScope = useRef<string | null>(null);
  useEffect(() => {
    if (selection === null) return;
    const controller = new AbortController();
    if (lastScope.current !== selection.id) {
      setRecord(null);
      setEffectiveOpen(false);
      setEffectiveParts(null);
    }
    lastScope.current = selection.id;
    void loadDetail(selection, controller.signal);
    return () => controller.abort();
  }, [loadDetail, selection, refreshRevision]);

  useEffect(() => {
    if (!effectiveOpen || !selection || (selection.kind !== "space" && selection.kind !== "worker")) {
      setEffectiveParts(null);
      setEffectiveLoading(false);
      return;
    }
    const client = clientRef.current;
    if (!client) return;
    const controller = new AbortController();
    setEffectiveLoading(true);
    const chain: { id: string; label: string; promptName: string }[] = [
      { id: "hub", label: "Hub", promptName: "myrlet" },
      { id: selection.id, label: selection.kind === "space" ? `Space · ${selection.label}` : `Worker · ${selection.label}`, promptName: selection.promptName },
    ];
    void Promise.all(
      chain.map(async (entry) => {
        try {
          const doc = await client.getPrompt(entry.id, controller.signal);
          return { label: entry.label, promptName: entry.promptName, text: doc.text };
        } catch (err) {
          if (err instanceof HubApiError && err.status === 404) return null;
          throw err;
        }
      }),
    )
      .then((results) => {
        if (controller.signal.aborted) return;
        setEffectiveParts(results.filter((x): x is { label: string; promptName: string; text: string } => x !== null));
      })
      .catch(() => {
        if (!controller.signal.aborted) setEffectiveParts([]);
      })
      .finally(() => {
        if (!controller.signal.aborted) setEffectiveLoading(false);
      });
    return () => controller.abort();
  }, [effectiveOpen, selection, clientRef, refreshRevision]);

  const configured = useMemo(() => summaries, [summaries]);
  const summary = selectedId === null ? null : (configured.get(selectedId) ?? null);
  const actionErrorForSelection =
    selectedId !== null && actionError?.id === selectedId
      ? actionError.message
      : null;

  const handleRefresh = (): void => {
    void loadList();
    if (selection !== null) {
      void loadDetail(selection);
    }
  };

  const save = async (text: string): Promise<boolean> => {
    const client = clientRef.current;
    const target = selectionRef.current;
    if (client === null || target === null) return false;
    const targetId = target.id;
    if (!beginWrite(targetId)) return false;
    setActionError(null);
    try {
      const saved = await client.updatePrompt(targetId, { text });
      // The configured list is global, so it always reflects the write.
      setSummaries((current) => {
        const next = new Map(current);
        next.set(saved.id, {
          id: saved.id,
          name: saved.name,
          byteLength: new TextEncoder().encode(saved.text).length,
          isDefault: saved.isDefault,
          createdAtMs: saved.createdAtMs,
          updatedAtMs: saved.updatedAtMs,
        });
        return next;
      });
      setDraftForScope(targetId, null);
      if (selectionRef.current?.id !== targetId) {
        // The operator moved on; the newer selection owns the visible record.
        return false;
      }
      detailTokenRef.current += 1;
      setDetailLoading(false);
      setRecord(saved);
      return true;
    } catch (error: unknown) {
      if (selectionRef.current?.id === targetId) {
        setActionError({
          id: targetId,
          message: describeHubError(error, "The Prompt could not be saved."),
        });
      }
      return false;
    } finally {
      endWrite(targetId);
    }
  };

  const remove = async (): Promise<boolean> => {
    const client = clientRef.current;
    const target = selectionRef.current;
    if (client === null || target === null) return false;
    const targetId = target.id;
    if (!beginWrite(targetId)) return false;
    setDraftForScope(targetId, null);
    setActionError(null);
    try {
      await client.deletePrompt(targetId);
      // The configured list is global, so it always reflects the write.
      setSummaries((current) => {
        if (!current.has(targetId)) return current;
        const next = new Map(current);
        next.delete(targetId);
        return next;
      });
      setDraftForScope(targetId, null);
      if (selectionRef.current?.id !== targetId) {
        // The operator moved on; the newer selection owns the visible record.
        return false;
      }
      detailTokenRef.current += 1;
      setDetailLoading(false);
      setRecord(null);
      if (target.kind === "named") {
        setSelection(hubTarget());
      }
      return true;
    } catch (error: unknown) {
      if (selectionRef.current?.id === targetId) {
        setActionError({
          id: targetId,
          message: describeHubError(error, "The Prompt could not be deleted."),
        });
      }
      return false;
    } finally {
      endWrite(targetId);
    }
  };

  return (
    <SettingsDialog wide label="Prompts" icon={<BookText size={15} aria-hidden />}
      onClose={requestClose} closeRef={closeRef} returnFocus={returnFocusRef}
      onRefresh={handleRefresh} busy={listLoading || saving}
      meta={<>
        <span className="prompts-modal-count tabular">{configured.size}</span>
        <span className="prompts-modal-order" title="Configured Prompts are delivered together in order (Hub → Space → Worker) in each Task's immutable first-claim Context snapshot; unconfigured scopes are omitted">
          Effective order: Hub → Space → Worker
        </span>
      </>}>
      {confirmDiscardClose ? (
        <div
          className="prompts-confirm"
          role="alertdialog"
          aria-label="Unsaved Prompt changes"
          onKeyDown={discardConfirmKeyDown}
        >
          <p className="prompts-confirm-text">
            Discard unsaved edits in {drafts.size} {drafts.size === 1 ? "scope" : "scopes"}?
          </p>
          <div className="prompts-confirm-actions">
            <Button
              ref={keepEditingRef}
              size="sm"
              onClick={cancelDiscardConfirm}
            >
              Keep editing
            </Button>
            <Button
              size="sm" variant="danger"
              onClick={() => {
                closeDiscardConfirm();
                onClose();
              }}
            >
              Discard &amp; close
            </Button>
          </div>
        </div>
      ) : null}

      <MasterDetail>
        <aside className="settings-rail" aria-label="Prompt scopes">
          {listError !== null ? (
            <p className="prompts-empty prompts-error" role="alert">
              {listError}
            </p>
          ) : listLoading && configured.size === 0 ? (
            <p className="prompts-empty">Loading Prompts…</p>
          ) : (
            <PromptScopeTree
              spaces={spaces}
              workers={workers}
              configured={configured}
              unsavedScopes={drafts}
              selection={selection}
              onSelect={setSelection}
            />
          )}
        </aside>

        <PromptPreview
          selection={selection}
          summary={summary}
          record={record}
          loading={detailLoading}
          error={detailError}
          saving={saving}
          canManage={canManage}
          actionError={actionErrorForSelection}
          unsavedDraft={selectedId === null ? undefined : drafts.get(selectedId)}
          effectiveOpen={effectiveOpen}
          effectiveLoading={effectiveLoading}
          effectiveParts={effectiveParts}
          onToggleEffective={selection && (selection.kind === "space" || selection.kind === "worker")
            ? () => setEffectiveOpen(v => !v)
            : undefined}
          onDraftChange={(text) => {
            if (selectedId !== null) setDraftForScope(selectedId, text);
          }}
          onCopyText={onCopyText}
          onSave={save}
          onDelete={remove}
          onDismissActionError={() => setActionError(null)}
        />
      </MasterDetail>
    </SettingsDialog>
  );
}
