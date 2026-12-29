import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { makeSnapshot } from "../../test/fixtures";
import { WorkerClaims } from "./WorkerClaims";

afterEach(cleanup);

it("breaks down only complete online occupancy and bounds the separate claimable queue", () => {
  const assignments = [makeSnapshot("held-slot", { status: "idle", title: "Review" })];
  const queued = makeSnapshot("queued", { title: "Deploy" });
  const onSelectTask = vi.fn();
  const claims = (busy: number, online: boolean) => (
    <WorkerClaims assignments={assignments} tasks={[...assignments, queued]} busy={busy} online={online}
      capacity={3} claimableTaskIds={[queued.id, "q2", "q3", "q4", "q5", "q6", "q7"]} onSelectTask={onSelectTask} />
  );
  const view = render(claims(2, true));
  expect(screen.getByText(/1 more claims outside/)).toBeTruthy();
  expect(screen.queryByText("1 Idle")).toBeNull();
  expect(screen.getByText("+1 more claimable Tasks")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "q7" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Deploy" }));
  expect(onSelectTask).toHaveBeenCalledWith(queued.id);
  view.rerender(claims(1, true));
  expect(screen.getByText("1 Idle").querySelector('svg[data-status="idle"]')).toBeTruthy();
  expect(screen.queryByText(/more claims outside/)).toBeNull();
  view.rerender(claims(1, false));
  expect(screen.queryByText("1 Idle")).toBeNull();
});
