import { useEffect, useReducer, useRef, useState, type RefObject } from "react";
import type { HubClient } from "../../api/client";
import { describeHubError } from "../../api/errors";
import { HubApiError } from "../../api/http";
import type { PromptRecord, PromptSummary } from "../../api/types";

interface Detail {
  record: PromptRecord | null;
  loading: boolean;
  error: string | null;
}

const empty: Detail = { record: null, loading: false, error: null };

/** One scope per read. Manual and live refreshes have the same lifetime. */
export function usePromptRecord(client: HubClient | null, id: string, revision: string) {
  const [detail, setDetail] = useState({ ...empty, id, loading: true });
  const read = useRef<{ id: string; controller: AbortController } | null>(null);
  useEffect(() => {
    if (!client) {
      setDetail({ ...empty, id, error: "Prompts are unavailable without a Hub connection." });
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    read.current = { id, controller };
    setDetail(previous => ({ ...empty, id, loading: true, record: previous.id === id ? previous.record : null }));
    void client.getPrompt(id, signal).then(record => {
      if (!signal.aborted) setDetail({ ...empty, id, record });
    }).catch(error => {
      if (signal.aborted) return;
      // Only an actual 404 is an unset scope, including in effective previews.
      setDetail({ ...empty, id, error: error instanceof HubApiError && error.status === 404
        ? null : describeHubError(error, "Failed to read the Prompt.") });
    });
    return () => {
      controller.abort();
      read.current = null;
    };
  }, [client, id, revision]);

  const current = () => read.current?.id === id;
  function replace(record: PromptRecord | null) {
    if (read.current?.id !== id) return;
    read.current.controller.abort();
    setDetail({ ...empty, id, record });
  }
  return { detail: detail.id === id ? detail : { ...empty, loading: true }, current, replace };
}

/** Catalog and writes survive scope navigation; editor state belongs to the selected scope. */
export function usePrompts(clientRef: RefObject<HubClient | null>, id: string, refreshRevision?: number) {
  const [manual, refresh] = useReducer(n => n + 1, 0);
  const revision = `${refreshRevision}:${manual}`;
  const client = clientRef.current;
  const { detail, current: isSelected, replace } = usePromptRecord(client, id, revision);
  const [configured, setConfigured] = useState<ReadonlyMap<string, PromptSummary>>(() => new Map());
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);
  const catalog = useRef<AbortController | null>(null);
  const [catalogVersion, reloadCatalog] = useReducer(n => n + 1, 0);
  useEffect(() => {
    if (!client) {
      setListLoading(false);
      return;
    }
    const controller = new AbortController();
    catalog.current = controller;
    const { signal } = controller;
    setListLoading(true);
    setListError(null);
    void client.listPrompts(signal).then(({ prompts }) => {
      if (!signal.aborted) setConfigured(new Map(prompts.map(summary => [summary.id, summary])));
    }).catch(error => {
      if (!signal.aborted) setListError(describeHubError(error, "Failed to load the Prompts."));
    }).finally(() => {
      if (signal.aborted) return;
      catalog.current = null;
      setListLoading(false);
    });
    return () => controller.abort();
  }, [client, revision, catalogVersion]);

  // A synchronous lock prevents double submission before React commits the disabled controls.
  const writes = useRef(new Set<string>());
  const [pending, setPending] = useState<ReadonlySet<string>>(() => new Set());
  const [failure, setFailure] = useState<{ id: string; message: string } | null>(null);
  const [drafts, setDrafts] = useState<ReadonlyMap<string, string>>(() => new Map());
  function setDraft(text: string | null) {
    setDrafts(current => {
      const next = new Map(current);
      if (text === null) next.delete(id);
      else next.set(id, text);
      return next;
    });
  }

  async function write(text: string | null) {
    if (!client || writes.current.has(id)) return false;
    setFailure(null);
    writes.current.add(id);
    setPending(new Set(writes.current));
    try {
      let saved: PromptRecord | null = null;
      if (text === null) await client.deletePrompt(id);
      else saved = await client.updatePrompt(id, { text });
      if (clientRef.current !== client) return false;
      // A catalog read started before the receipt cannot supersede it.
      if (catalog.current) {
        catalog.current.abort();
        reloadCatalog();
      }
      setConfigured(current => {
        const next = new Map(current);
        if (saved) {
          const { text, ...summary } = saved;
          next.set(id, { ...summary, byteLength: new TextEncoder().encode(text).length });
        } else next.delete(id);
        return next;
      });
      setDraft(null);
      replace(saved);
      return true;
    } catch (error) {
      if (isSelected() && clientRef.current === client) {
        const fallback = text === null ? "The Prompt could not be deleted." : "The Prompt could not be saved.";
        setFailure({ id, message: describeHubError(error, fallback) });
      }
      return false;
    } finally {
      writes.current.delete(id);
      setPending(new Set(writes.current));
    }
  }

  return {
    configured, listLoading, listError, detail, revision, refresh, drafts, setDraft, write,
    saving: pending.has(id), actionError: failure?.id === id ? failure.message : null,
    dismissError: () => setFailure(null),
  };
}
