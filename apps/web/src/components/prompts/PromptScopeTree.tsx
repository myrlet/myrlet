/**
 * Left rail of the Prompts modal.
 *
 * There are exactly three Prompt scopes, and each holds at most one Prompt:
 * the Hub (`myrlet`), every Space (`space:<id>`), and every Worker
 * (`worker:<id>`). A scope is rendered as one entity with a Configured / Not
 * set status; selecting it previews that scope's single Prompt.
 */

import { FileText, Globe, Folder, Server } from "lucide-react";

import type { PromptSummary, WorkerRecord } from "../../api/types";
import { workerLabel } from "../../model/workerPresence";
import type { TaskSpaceSummary } from "../../model/taskSpaces";

export type ScopeKind = "hub" | "space" | "worker" | "named";

/** One selectable Prompt: Hub, Space, Worker, or an independent named key. */
export interface ScopeTarget {
  /** The Prompt ID: `hub`, `space:<spaceId>`, `worker:<workerId>`, or a named key. */
  readonly id: string;
  readonly kind: ScopeKind;
  /** The name rendered as the scope's identity. */
  readonly label: string;
  /** The Prompt name the Hub reports (`myrlet`, Space id, Worker id, or named key). */
  readonly promptName: string;
}

export type PromptSelection = ScopeTarget;

export interface PromptScopeTreeProps {
  readonly spaces: readonly TaskSpaceSummary[];
  readonly workers: readonly WorkerRecord[];
  /** Configured Prompts by Prompt ID; a missing key means the scope is unset. */
  readonly configured: ReadonlyMap<string, PromptSummary>;
  /** Scopes with in-memory unsaved edits. */
  readonly unsavedScopes?: ReadonlyMap<string, string>;
  readonly selection: PromptSelection | null;
  readonly onSelect: (target: ScopeTarget) => void;
}

interface ScopeRowProps {
  readonly target: ScopeTarget;
  readonly summary: PromptSummary | null;
  readonly unsaved: boolean;
  readonly selection: PromptSelection | null;
  readonly onSelect: (target: ScopeTarget) => void;
}

const SCOPE_ICONS = {
  hub: Globe,
  space: Folder,
  worker: Server,
  named: FileText,
} as const;

function ScopeRow({ target, summary, unsaved, selection, onSelect }: ScopeRowProps) {
  const configured = summary !== null;
  const active = selection?.id === target.id;
  const Icon = SCOPE_ICONS[target.kind];
  const baseStatus = !configured
    ? "Not set"
    : summary.isDefault
      ? "Configured · Myrlet default"
      : target.kind === "hub"
        ? "Configured · Customized"
        : "Configured";
  const status = unsaved ? `${baseStatus} · Unsaved` : baseStatus;

  return (
    <button
      type="button"
      className="prompts-scope-row"
      data-active={active ? "true" : undefined}
      aria-current={active ? "true" : undefined}
      title={configured ? `${target.promptName} · ${summary.byteLength} B` : "Not set"}
      onClick={() => onSelect(target)}
    >
      <Icon size={12} strokeWidth={1.75} className="prompts-scope-icon" aria-hidden="true" />
      <span className="prompts-scope-name truncate">{target.label}</span>
      <span
        className="prompts-scope-status"
        data-configured={configured ? "true" : undefined}
        data-default={summary?.isDefault ? "true" : undefined}
      >
        {status}
      </span>
    </button>
  );
}

export function PromptScopeTree({
  spaces,
  workers,
  configured,
  unsavedScopes,
  selection,
  onSelect,
}: PromptScopeTreeProps) {
  const hub: ScopeTarget = { id: "hub", kind: "hub", label: "Hub", promptName: "myrlet" };
  const namedPrompts = Array.from(configured.values()).filter(
    (item) => item.id !== "hub" && !item.id.startsWith("space:") && !item.id.startsWith("worker:"),
  );

  return (
    <nav className="prompts-tree" aria-label="Prompt scopes">
      <section className="prompts-section" aria-label="Hub prompt">
        <header className="prompts-section-head">
          <span className="prompts-section-title">Hub</span>
          <span className="prompts-section-badge">myrlet</span>
        </header>
        <ul className="prompts-scope-list">
          <li>
            <ScopeRow
              target={hub}
              summary={configured.get(hub.id) ?? null}
              unsaved={unsavedScopes?.has(hub.id) ?? false}
              selection={selection}
              onSelect={onSelect}
            />
          </li>
        </ul>
      </section>

      <section className="prompts-section" aria-label="Space prompts">
        <header className="prompts-section-head">
          <span className="prompts-section-title">Spaces</span>
          <span className="prompts-scope-group-count tabular">{spaces.length}</span>
        </header>
        {spaces.length === 0 ? (
          <p className="prompts-tree-none">No Spaces</p>
        ) : (
          <ul className="prompts-scope-list">
            {spaces.map((space) => {
              const target: ScopeTarget = {
                id: `space:${space.id}`,
                kind: "space",
                label: space.name === space.id ? space.id : `${space.name} · ${space.id}`,
                promptName: space.id,
              };
              return (
                <li key={target.id}>
                  <ScopeRow
                    target={target}
                    summary={configured.get(target.id) ?? null}
                    unsaved={unsavedScopes?.has(target.id) ?? false}
                    selection={selection}
                    onSelect={onSelect}
                  />
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section className="prompts-section" aria-label="Worker prompts">
        <header className="prompts-section-head">
          <span className="prompts-section-title">Workers</span>
          <span className="prompts-scope-group-count tabular">{workers.length}</span>
        </header>
        {workers.length === 0 ? (
          <p className="prompts-tree-none">No Workers</p>
        ) : (
          <ul className="prompts-scope-list">
            {workers.map((worker) => {
              const target: ScopeTarget = {
                id: `worker:${worker.workerId}`,
                kind: "worker",
                label: workerLabel(worker),
                promptName: worker.workerId,
              };
              return (
                <li key={target.id}>
                  <ScopeRow
                    target={target}
                    summary={configured.get(target.id) ?? null}
                    unsaved={unsavedScopes?.has(target.id) ?? false}
                    selection={selection}
                    onSelect={onSelect}
                  />
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section className="prompts-section" aria-label="Named prompts">
        <header className="prompts-section-head">
          <span className="prompts-section-title">Named</span>
          <span className="prompts-scope-group-count tabular">{namedPrompts.length}</span>
        </header>
        {namedPrompts.length === 0 ? (
          <p className="prompts-tree-none">No named Prompts</p>
        ) : (
          <ul className="prompts-scope-list">
            {namedPrompts.map((item) => {
              const target: ScopeTarget = {
                id: item.id,
                kind: "named",
                label: item.name || item.id,
                promptName: item.id,
              };
              return (
                <li key={target.id}>
                  <ScopeRow
                    target={target}
                    summary={item}
                    unsaved={unsavedScopes?.has(target.id) ?? false}
                    selection={selection}
                    onSelect={onSelect}
                  />
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </nav>
  );
}
