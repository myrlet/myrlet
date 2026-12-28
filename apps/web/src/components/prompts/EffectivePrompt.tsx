import { lazy, Suspense } from "react";
import type { HubClient } from "../../api/client";
import type { PromptRecord } from "../../api/types";
import { hubPrompt, type PromptSelection } from "./PromptScopeTree";
import { usePromptRecord } from "./usePrompts";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

export function PromptMarkdown({ text }: { text: string }) {
  return <Suspense fallback={<pre className="prompts-raw-text">{text}</pre>}>
    <ResultMarkdown markdown={text} />
  </Suspense>;
}

/** Reuse the selected scope's read and write receipt; only the Hub text is missing. */
export function EffectivePrompt({ client, revision, selection, record, loading, error }: {
  client: HubClient | null;
  revision: string;
  selection: PromptSelection;
  record: PromptRecord | null;
  loading: boolean;
  error: string | null;
}) {
  const { detail: hub } = usePromptRecord(client, hubPrompt.id, revision);
  if (error || hub.error) return <p className="prompts-empty prompts-error" role="alert">{error || hub.error}</p>;
  if (loading || hub.loading) return <p className="prompts-empty">Loading effective prompt chain…</p>;
  const parts = [hub.record, record].filter(part => part !== null);
  if (!parts.length) return <p className="prompts-empty">No configured prompts in this chain.</p>;
  const label = `${selection.kind === "space" ? "Space" : "Worker"} · ${selection.label}`;
  return <div className="flex flex-col gap-5">
    {parts.map((part, idx) => (
      <section key={part.id} className="flex flex-col gap-2">
        <header className="flex flex-wrap items-baseline justify-between gap-x-2 border-b border-[var(--border-subtle)] pb-1.5 text-[length:var(--type-meta)] text-[var(--text-muted)]">
          <span className="font-medium text-[var(--text-secondary)]">{idx + 1}. {part.id === hubPrompt.id ? "Hub" : label}</span>
          {(part.id === hubPrompt.id || selection.kind === "worker") && <span className="mono">{part.name}</span>}
        </header>
        <PromptMarkdown text={part.text} />
      </section>
    ))}
  </div>;
}
