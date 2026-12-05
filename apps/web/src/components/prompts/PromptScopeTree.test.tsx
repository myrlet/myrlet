import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { PromptSummary, WorkerRecord } from "../../api/types";
import type { TaskWorkspaceSummary } from "../../model/taskWorkspaces";
import { PromptScopeTree } from "./PromptScopeTree";
import type { PromptSelection, ScopeBindings } from "./PromptScopeTree";

afterEach(cleanup);

const WORKSPACES: readonly TaskWorkspaceSummary[] = [
  { id: "audit97", name: "Audit 97", taskCount: 3 },
  { id: "general", name: "General", taskCount: 0 },
];

function worker(workerId: string, name: string): WorkerRecord {
  return {
    workerId,
    online: true,
    revoked: false,
    approval: "approved",
    permissionTier: "worker",
    activeTasks: 0,
    name,
    roles: [],
    inventory: null,
    unknownCapabilities: [],
    lastSeenAtMs: null,
  };
}

const WORKERS: readonly WorkerRecord[] = [worker("wkr_local", "local")];

const BINDINGS: ScopeBindings = {
  hub: ["Myrlet.md"],
  workspaces: new Map([["audit97", ["audit97.md"]]]),
  workers: new Map([["wkr_local", ["local.md"]]]),
};

const CATALOG: readonly PromptSummary[] = [
  { name: "deliverable-links", byteLength: 791, createdAtMs: 0, updatedAtMs: 0 },
  { name: "pr-review", byteLength: 100, createdAtMs: 0, updatedAtMs: 0 },
];

function renderTree(
  selection: PromptSelection | null = null,
  query = "",
): ReturnType<typeof vi.fn> {
  const onSelect = vi.fn();
  render(
    <PromptScopeTree
      workspaces={WORKSPACES}
      workers={WORKERS}
      bindings={BINDINGS}
      catalog={CATALOG}
      query={query}
      selection={selection}
      onSelect={onSelect}
    />,
  );
  return onSelect;
}

describe("PromptScopeTree", () => {
  it("renders each scope as one entity with Configured / Not set status", () => {
    renderTree();

    expect(screen.getByRole("button", { name: /Hub Configured/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /audit97 Configured/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /general Not set/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /local Configured/ })).toBeTruthy();

    // Base Prompt file names are not exposed as nested catalog leaves.
    expect(screen.queryByText("audit97.md")).toBeNull();
    expect(screen.queryByText("Myrlet.md")).toBeNull();
  });

  it("selects the single Base Prompt of a configured scope", () => {
    const onSelect = renderTree();

    fireEvent.click(screen.getByRole("button", { name: /audit97 Configured/ }));

    expect(onSelect).toHaveBeenCalledWith({
      kind: "base",
      name: "audit97.md",
      scope: "workspace:audit97",
      scopeLabel: "audit97",
      scopeKind: "workspace",
    });
  });

  it("reports an unset scope instead of pretending it has a prompt", () => {
    const onSelect = renderTree();

    fireEvent.click(screen.getByRole("button", { name: /general Not set/ }));

    expect(onSelect).toHaveBeenCalledWith({
      kind: "unset",
      scope: "workspace:general",
      scopeLabel: "general",
      scopeKind: "workspace",
    });
  });

  it("lists only on-demand catalog prompts and selects them", () => {
    const onSelect = renderTree();

    expect(screen.getByText("deliverable-links")).toBeTruthy();
    expect(screen.getByText("pr-review")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: /pr-review/ }));

    expect(onSelect).toHaveBeenCalledWith({ kind: "catalog", name: "pr-review" });
  });

  it("filters only the catalog, keeping scopes visible", () => {
    renderTree(null, "pr-");

    expect(screen.queryByText("deliverable-links")).toBeNull();
    expect(screen.getByText("pr-review")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Hub Configured/ })).toBeTruthy();
  });
});
