import { useEffect, useState } from "react";
import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { SearchResult } from "../api/types";
import type { WorkspaceHub } from "./workspaceHub";

export type SearchSession = Pick<WorkspaceHub, "clientRef" | "failSession">;

interface SearchPage {
  client: HubClient;
  query: string;
  kind?: SearchResult["kind"];
  results: SearchResult[];
  error?: string;
}

/** Local task filtering stays synchronous. Never show hits for another query or session. */
export function useHubSearch(session: SearchSession | undefined, query: string, kind?: SearchResult["kind"]) {
  const client = session?.clientRef.current;
  const failSession = session?.failSession;
  const [page, setPage] = useState<SearchPage>();
  const tooLong = new TextEncoder().encode(query).length > 256;
  const enabled = !!client?.search && !!query;
  useEffect(() => {
    setPage(undefined);
    if (!client || !enabled || tooLong) return;
    const controller = new AbortController();
    const { signal } = controller;
    const timer = window.setTimeout(async () => {
      try {
        const { results } = await client.search(query, signal, kind);
        if (!signal.aborted) setPage({ client, query, kind, results });
      } catch (err) {
        if (signal.aborted) return;
        if (err instanceof HubApiError && err.status === 401) failSession?.(client);
        setPage({ client, query, kind, results: [], error: "Hub search unavailable. Local task filtering still works." });
      }
    }, 220);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [client, enabled, failSession, kind, query, tooLong]);
  const current = page?.client === client && page?.query === query && page?.kind === kind ? page : undefined;
  const results = current?.results ?? [];
  const status = !enabled ? null : tooLong ? "Hub search supports up to 256 UTF-8 bytes."
    : !current ? "Searching the Hub…" : current.error ?? (results.length ? null : "No full-text matches across the Hub");
  return { results, status };
}
