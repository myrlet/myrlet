import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { PromptSummary, WorkerRecord } from "../../api/types";
import type { TaskSpaceSummary } from "../../model/taskSpaces";
import { PromptScopeTree } from "./PromptScopeTree";
import type { PromptSelection } from "./PromptScopeTree";

afterEach(cleanup);

const SPACES: readonly TaskSpaceSummary[] = [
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
    draining: false,
    activeTasks: 0,
    name,
    inventory: null,
    unknownCapabilities: [],
    lastSeenAtMs: null,
    metrics: { latest: null, freshness: "neverReported" },
  };
}

const WORKERS: readonly WorkerRecord[] = [worker("7A5SX6ZXDS3DRBGQ", "local")];

const CONFIGURED = new Map<string, PromptSummary>([
  [
    "hub",
    {
      id: "hub",
      name: "myrlet",
      byteLength: 42,
      isDefault: true,
      createdAtMs: 0,
      updatedAtMs: 1,
    },
  ],
  [
    "space:audit97",
    {
      id: "space:audit97",
      name: "audit97",
      byteLength: 17,
      isDefault: false,
      createdAtMs: 0,
      updatedAtMs: 1,
    },
  ],
  [
    "worker:7A5SX6ZXDS3DRBGQ",
    {
      id: "worker:7A5SX6ZXDS3DRBGQ",
      name: "7A5SX6ZXDS3DRBGQ",
      byteLength: 9,
      isDefault: false,
      createdAtMs: 0,
      updatedAtMs: 1,
    },
  ],
]);

function renderTree(
  selection: PromptSelection | null = null,
): ReturnType<typeof vi.fn> {
  const onSelect = vi.fn();
  render(
    <PromptScopeTree
      spaces={SPACES}
      workers={WORKERS}
      configured={CONFIGURED}
      selection={selection}
      onSelect={onSelect}
    />,
  );
  return onSelect;
}

describe("PromptScopeTree", () => {
  it("renders one row per scope with its configured source or Not set status", () => {
    renderTree();

    expect(screen.getByRole("button", { name: /Hub Configured · Myrlet default/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /Audit 97 · audit97 Configured/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /General · general Not set/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /local Configured/ })).toBeTruthy();
  });

  it("selects the Hub scope with its deterministic Prompt ID", () => {
    const onSelect = renderTree();

    fireEvent.click(screen.getByRole("button", { name: /Hub Configured/ }));

    expect(onSelect).toHaveBeenCalledWith({
      id: "hub",
      kind: "hub",
      label: "Hub",
      promptName: "myrlet",
    });
  });

  it("selects a Space scope by its space:<id> Prompt ID", () => {
    const onSelect = renderTree();

    fireEvent.click(screen.getByRole("button", { name: /Audit 97 · audit97 Configured/ }));

    expect(onSelect).toHaveBeenCalledWith({
      id: "space:audit97",
      kind: "space",
      label: "Audit 97 · audit97",
      promptName: "audit97",
    });
  });

  it("marks an unconfigured Space as Not set instead of pretending it has a Prompt", () => {
    const onSelect = renderTree();

    fireEvent.click(screen.getByRole("button", { name: /General · general Not set/ }));

    expect(onSelect).toHaveBeenCalledWith({
      id: "space:general",
      kind: "space",
      label: "General · general",
      promptName: "general",
    });
  });

  it("selects a Worker scope by its worker:<id> Prompt ID", () => {
    const onSelect = renderTree();

    fireEvent.click(screen.getByRole("button", { name: /local Configured/ }));

    expect(onSelect).toHaveBeenCalledWith({
      id: "worker:7A5SX6ZXDS3DRBGQ",
      kind: "worker",
      label: "local",
      promptName: "7A5SX6ZXDS3DRBGQ",
    });
  });
});
