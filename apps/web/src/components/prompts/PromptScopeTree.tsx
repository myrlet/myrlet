/**
 * Left rail of the Prompts modal.
 *
 * The product model has exactly two loading semantics:
 *   - Base Prompts: one always-loaded prompt per Hub / Workspace / Worker scope.
 *   - Prompt Catalog: independent, reusable prompts loaded on demand.
 *
 * A scope is rendered as an entity, never as a folder containing prompt files:
 * its single Base Prompt is opened by clicking the scope row.
 */

import { FileText, Folder, Globe, Server } from "lucide-react";

import type { PromptSummary, WorkerRecord } from "../../api/types";
import { workerLabel } from "../../model/workerPresence";

export interface ScopeBindings {
  readonly hub: readonly string[];
  readonly workspaces: ReadonlyMap<string, readonly string[]>;
  readonly workers: ReadonlyMap<string, readonly string[]>;
}

export type ScopeKind = "hub" | "workspace" | "worker";

/** A Hub Workspace as far as prompt bindings are concerned. */
export interface PromptWorkspaceScope {
  readonly id: string;
}

export type PromptSelection =
  | {
      readonly kind: "base";
      readonly name: string;
      readonly scope: string;
      readonly scopeLabel: string;
      readonly scopeKind: ScopeKind;
    }
  | { readonly kind: "catalog"; readonly name: string }
  | {
      readonly kind: "unset";
      readonly scope: string;
      readonly scopeLabel: string;
      readonly scopeKind: ScopeKind;
    };

export interface PromptScopeTreeProps {
  readonly workspaces: readonly PromptWorkspaceScope[];
  readonly workers: readonly WorkerRecord[];
  readonly bindings: ScopeBindings;
  /** Catalog prompts only: entries not bound to any loaded scope. */
  readonly catalog: readonly PromptSummary[];
  readonly query: string;
  readonly selection: PromptSelection | null;
  readonly onSelect: (selection: PromptSelection) => void;
}

interface ScopeRowProps {
  readonly scope: string;
  readonly scopeLabel: string;
  readonly scopeKind: ScopeKind;
  readonly basePrompt: string | null;
  readonly boundCount: number;
  readonly selection: PromptSelection | null;
  readonly onSelect: (selection: PromptSelection) => void;
}

const SCOPE_ICONS = {
  hub: Globe,
  workspace: Folder,
  worker: Server,
} as const;

function ScopeRow({
  scope,
  scopeLabel,
  scopeKind,
  basePrompt,
  boundCount,
  selection,
  onSelect,
}: ScopeRowProps) {
  const configured = basePrompt !== null;
  const active =
    configured &&
    selection?.kind === "base" &&
    selection.scope === scope;
  const Icon = SCOPE_ICONS[scopeKind];
  const title = configured
    ? `${basePrompt}${boundCount > 1 ? ` (+${boundCount - 1} more bound)` : ""}`
    : "No Base Prompt set";

  return (
    <button
      type="button"
      className="prompts-scope-row"
      data-active={active ? "true" : undefined}
      aria-current={active ? "true" : undefined}
      title={title}
      onClick={() =>
        onSelect(
          configured
            ? { kind: "base", name: basePrompt, scope, scopeLabel, scopeKind }
            : { kind: "unset", scope, scopeLabel, scopeKind },
        )
      }
    >
      <Icon size={12} strokeWidth={1.75} className="prompts-scope-icon" aria-hidden="true" />
      <span className="prompts-scope-name truncate">{scopeLabel}</span>
      <span className="prompts-scope-status" data-configured={configured ? "true" : undefined}>
        {configured ? "Configured" : "Not set"}
      </span>
    </button>
  );
}

export function PromptScopeTree({
  workspaces,
  workers,
  bindings,
  catalog,
  query,
  selection,
  onSelect,
}: PromptScopeTreeProps) {
  const queryLower = query.trim().toLowerCase();
  const catalogItems = queryLower
    ? catalog.filter((item) => item.name.toLowerCase().includes(queryLower))
    : catalog;

  return (
    <nav className="prompts-tree" aria-label="Prompts">
      <section className="prompts-section" aria-label="Base prompts">
        <header className="prompts-section-head">
          <span className="prompts-section-title">Base Prompts</span>
          <span className="prompts-section-badge">Always Loaded</span>
        </header>

        <ul className="prompts-scope-list">
          <li>
            <ScopeRow
              scope="hub"
              scopeLabel="Hub"
              scopeKind="hub"
              basePrompt={bindings.hub[0] ?? null}
              boundCount={bindings.hub.length}
              selection={selection}
              onSelect={onSelect}
            />
          </li>
        </ul>

        <div className="prompts-scope-group">
          <div className="prompts-scope-group-head">
            <Folder size={11} strokeWidth={1.75} aria-hidden="true" />
            <span>Workspaces</span>
            <span className="prompts-scope-group-count tabular">{workspaces.length}</span>
          </div>
          {workspaces.length === 0 ? (
            <p className="prompts-tree-none">No workspaces</p>
          ) : (
            <ul className="prompts-scope-list prompts-scope-list-nested">
              {workspaces.map((workspace) => {
                const bound = bindings.workspaces.get(workspace.id) ?? [];
                return (
                  <li key={workspace.id}>
                    <ScopeRow
                      scope={`workspace:${workspace.id}`}
                      scopeLabel={workspace.id}
                      scopeKind="workspace"
                      basePrompt={bound[0] ?? null}
                      boundCount={bound.length}
                      selection={selection}
                      onSelect={onSelect}
                    />
                  </li>
                );
              })}
            </ul>
          )}
        </div>

        <div className="prompts-scope-group">
          <div className="prompts-scope-group-head">
            <Server size={11} strokeWidth={1.75} aria-hidden="true" />
            <span>Workers</span>
            <span className="prompts-scope-group-count tabular">{workers.length}</span>
          </div>
          {workers.length === 0 ? (
            <p className="prompts-tree-none">No workers</p>
          ) : (
            <ul className="prompts-scope-list prompts-scope-list-nested">
              {workers.map((worker) => {
                const bound = bindings.workers.get(worker.workerId) ?? [];
                return (
                  <li key={worker.workerId}>
                    <ScopeRow
                      scope={`worker:${worker.workerId}`}
                      scopeLabel={workerLabel(worker)}
                      scopeKind="worker"
                      basePrompt={bound[0] ?? null}
                      boundCount={bound.length}
                      selection={selection}
                      onSelect={onSelect}
                    />
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </section>

      <section className="prompts-section" aria-label="Prompt catalog">
        <header className="prompts-section-head">
          <span className="prompts-section-title">Prompt Catalog</span>
          <span className="prompts-section-badge">On Demand</span>
        </header>
        {catalogItems.length === 0 ? (
          <p className="prompts-tree-none">
            {queryLower ? "No catalog prompts match." : "No on-demand prompts."}
          </p>
        ) : (
          <ul className="prompts-scope-list">
            {catalogItems.map((item) => {
              const active =
                selection?.kind === "catalog" && selection.name === item.name;
              return (
                <li key={item.name}>
                  <button
                    type="button"
                    className="prompts-tree-leaf"
                    data-active={active ? "true" : undefined}
                    aria-current={active ? "true" : undefined}
                    onClick={() => onSelect({ kind: "catalog", name: item.name })}
                    title={item.name}
                  >
                    <FileText
                      size={12}
                      strokeWidth={1.75}
                      className="prompts-leaf-icon"
                      aria-hidden="true"
                    />
                    <span className="prompts-item-name mono truncate">{item.name}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </nav>
  );
}
