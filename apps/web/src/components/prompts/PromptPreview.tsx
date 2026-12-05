/**
 * Right pane of the Prompts modal.
 *
 * Previewing a Base Prompt says which scope always loads it; previewing a
 * catalog entry says it is on demand. An unset scope renders an explicit
 * empty state instead of an empty or misleading prompt.
 */

import { lazy, Suspense } from "react";
import { Copy, Folder, Globe, Server } from "lucide-react";

import type { PromptRecord, PromptSummary } from "../../api/types";
import { formatRelativeTime } from "../../format";
import type { PromptSelection } from "./PromptScopeTree";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

export interface PromptPreviewProps {
  readonly selection: PromptSelection | null;
  readonly listLoading: boolean;
  readonly name: string | null;
  readonly summary: PromptSummary | null;
  readonly record: PromptRecord | null;
  readonly scopes: readonly string[];
  readonly loading: boolean;
  readonly error: string | null;
  readonly onCopyText: (label: string, text: string) => void;
}

type UnsetSelection = Extract<PromptSelection, { kind: "unset" }>;

const SCOPE_ICONS = {
  hub: Globe,
  workspace: Folder,
  worker: Server,
} as const;

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  return `${(kib / 1024).toFixed(1)} MiB`;
}

function scopePhrase(selection: UnsetSelection): string {
  if (selection.scopeKind === "hub") return "Hub";
  if (selection.scopeKind === "workspace") return `Workspace “${selection.scopeLabel}”`;
  return `Worker “${selection.scopeLabel}”`;
}

function UnsetScopePreview({ selection }: { readonly selection: UnsetSelection }) {
  const Icon = SCOPE_ICONS[selection.scopeKind];
  return (
    <div className="prompts-scope-unset">
      <Icon size={20} strokeWidth={1.5} aria-hidden="true" />
      <h3>No base prompt set</h3>
      <p>
        {scopePhrase(selection)} has no Base Prompt. Tasks in this scope start without
        always-loaded instructions.
      </p>
    </div>
  );
}

export function PromptPreview({
  selection,
  listLoading,
  name,
  summary,
  record,
  scopes,
  loading,
  error,
  onCopyText,
}: PromptPreviewProps) {
  if (selection === null) {
    return (
      <main className="prompts-preview" aria-label="Prompt preview">
        <div className="prompts-preview-empty">
          {listLoading ? "Loading…" : "Select a prompt to preview."}
        </div>
      </main>
    );
  }

  if (selection.kind === "unset") {
    return (
      <main className="prompts-preview" aria-label="Prompt preview">
        <UnsetScopePreview selection={selection} />
      </main>
    );
  }

  const kicker =
    selection.kind === "base"
      ? "Base Prompt · Always loaded"
      : "Prompt Catalog · On demand";

  return (
    <main className="prompts-preview" aria-label="Prompt preview">
      <div className="prompts-preview-head">
        <div className="prompts-preview-identity">
          <span className="prompts-preview-kicker">{kicker}</span>
          <h3 className="prompts-preview-name mono">{name}</h3>
          <div className="prompts-preview-meta-row">
            {summary ? (
              <span className="prompts-preview-meta tabular">
                {formatBytes(summary.byteLength)} · Updated{" "}
                {formatRelativeTime(summary.updatedAtMs)}
              </span>
            ) : null}
            {scopes.length > 0 ? (
              <span className="prompts-scope-tags">
                {scopes.map((scope) => (
                  <span key={scope} className="prompts-scope-tag">
                    {scope}
                  </span>
                ))}
              </span>
            ) : (
              <span className="prompts-scope-tag">On demand</span>
            )}
          </div>
        </div>
        <div className="prompts-preview-tools">
          {record !== null ? (
            <button
              type="button"
              className="prompts-copy-btn"
              onClick={() => onCopyText(`Prompt ${record.name}`, record.text)}
              title="Copy prompt text"
            >
              <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
              <span>Copy</span>
            </button>
          ) : null}
        </div>
      </div>

      <div className="prompts-preview-content">
        {error ? (
          <p className="prompts-empty prompts-error" role="alert">
            {error}
          </p>
        ) : loading || record === null ? (
          <p className="prompts-empty">Loading prompt…</p>
        ) : (
          <Suspense fallback={<pre className="prompts-raw-text">{record.text}</pre>}>
            <ResultMarkdown markdown={record.text} />
          </Suspense>
        )}
      </div>
    </main>
  );
}
