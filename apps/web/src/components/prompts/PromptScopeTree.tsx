/**
 * Left rail of the Prompts modal.
 *
 * There are exactly three Prompt scopes, and each holds at most one Prompt:
 * the Hub (`myrlet`), every Space (`space:<id>`), and every Worker
 * (`worker:<id>`). A scope is rendered as one entity with a Configured / Not
 * set status; selecting it previews that scope's single Prompt.
 */

import { FileText, Globe, Folder, Server } from "lucide-react";
import type { ReactNode } from "react";

import type { PromptSummary, WorkerRecord } from "../../api/types";
import { workerLabel } from "../../model/workerPresence";
import type { TaskSpaceSummary } from "../../model/taskSpaces";

type ScopeKind = "hub" | "space" | "worker" | "named";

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

function renderGroup(title: string, ariaLabel: string, empty: string, rows: readonly ReactNode[]) {
  return (
    <section className="prompts-section" aria-label={ariaLabel}>
      <header className="prompts-section-head">
        <span className="prompts-section-title">{title}</span>
        <span className="prompts-scope-group-count tabular">{rows.length}</span>
      </header>
      {rows.length === 0 ? (
        <p className="prompts-tree-none">{empty}</p>
      ) : (
        <ul className="prompts-scope-list">{rows}</ul>
      )}
    </section>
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

  function renderRow(target: ScopeTarget, summary = configured.get(target.id) ?? null) {
    return (
      <li key={target.id}>
        <ScopeRow
          target={target}
          summary={summary}
          unsaved={unsavedScopes?.has(target.id) ?? false}
          selection={selection}
          onSelect={onSelect}
        />
      </li>
    );
  }

  const spaceRows = spaces.map((space) =>
    renderRow({
      id: `space:${space.id}`,
      kind: "space",
      label: space.name === space.id ? space.id : `${space.name} · ${space.id}`,
      promptName: space.id,
    }),
  );
  const workerRows = workers.map((worker) =>
    renderRow({
      id: `worker:${worker.workerId}`,
      kind: "worker",
      label: workerLabel(worker),
      promptName: worker.workerId,
    }),
  );
  const namedRows = namedPrompts.map((item) =>
    renderRow(
      { id: item.id, kind: "named", label: item.name || item.id, promptName: item.id },
      item,
    ),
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

      {renderGroup("Spaces", "Space prompts", "No Spaces", spaceRows)}
      {renderGroup("Workers", "Worker prompts", "No Workers", workerRows)}
      {renderGroup("Named", "Named prompts", "No named Prompts", namedRows)}
    </nav>
  );
}
