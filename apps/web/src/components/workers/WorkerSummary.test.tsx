import { render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { makeWorker } from "../../test/fixtures";
import { WorkerDetailCanvas } from "./WorkerSummary";

it("shows only reported capacity and skips admin reads for a read-only viewer", () => {
  const props = {
    tasks: [],
    assignments: [],
    canManage: false,
    onApproveWorker: vi.fn(),
    onRotateWorker: vi.fn(),
    onRevokeWorker: vi.fn(),
    onUpdateWorker: vi.fn(),
    onFetchWorkerDetail: vi.fn(),
    onSelectTask: vi.fn(),
    onOpenPairing: vi.fn(),
    onCopyText: vi.fn(),
  };
  const worker = makeWorker("worker", { online: false, lastSeenAtMs: null, activeTasks: 1 });
  const view = render(<WorkerDetailCanvas {...props} worker={{ ...worker, inventory: null }} />);
  const capacity = screen.getByRole("region", { name: "Capacity" });
  expect(capacity.textContent).toContain("Not reported");
  expect(screen.getByText("Last contact unknown")).toBeTruthy();

  view.rerender(<WorkerDetailCanvas {...props} worker={worker} />);
  expect(capacity.textContent).toContain("2 slots last reported");
  view.rerender(<WorkerDetailCanvas {...props} worker={{ ...worker, online: true }} />);
  expect(capacity.textContent).toContain("1 / 2 occupied · 1 free");
  expect(screen.queryByText("Last contact unknown")).toBeNull();
  expect(screen.queryByRole("button", { name: "Edit" })).toBeNull();
  expect(props.onFetchWorkerDetail).not.toHaveBeenCalled();
  view.unmount();
});
