import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeWorker } from "../../test/fixtures";
import { SpaceAccess } from "./SpaceAccess";

afterEach(cleanup);

const SPACES = [
  { id: "general", name: "General", taskCount: 2, catalog: true },
  { id: "ops", name: "Ops", taskCount: 1, catalog: true },
];

describe("SpaceAccess", () => {
  it("allows an Admin to set and revoke explicit grants on a non-general Space", async () => {
    const worker = makeWorker("w_ops", { name: "ops-runner", online: true });
    const onSetGrant = vi.fn(async () => undefined);

    render(
      <SpaceAccess
        worker={worker}
        access={{
          spaces: SPACES,
          space: SPACES[1],
          onChange: vi.fn(),
          grants: {
            value: {
              spaceId: "ops",
              grants: [
                {
                  spaceId: "ops",
                  workerId: "w_ops",
                  level: "read",
                  createdAtMs: 1,
                  updatedAtMs: 1,
                },
              ],
            },
            retry: vi.fn(),
          },
          onSetGrant,
        }}
      />,
    );

    const trigger = screen.getByRole("button", { name: /Change Ops access for ops-runner/i });
    expect(trigger.textContent).toContain("Read");

    fireEvent.click(trigger);
    fireEvent.click(await screen.findByRole("menuitemradio", { name: "Collaborate" }));

    await waitFor(() => {
      expect(onSetGrant).toHaveBeenCalledWith("ops", "w_ops", "collaborate");
    });

    fireEvent.click(trigger);
    fireEvent.click(await screen.findByRole("menuitemradio", { name: "No grant" }));

    await waitFor(() => {
      expect(onSetGrant).toHaveBeenCalledWith("ops", "w_ops", null);
    });
  });

  it("keeps general and non-admin views read-only", () => {
    const worker = makeWorker("w_ops", { name: "ops-runner", online: true });
    const onSetGrant = vi.fn(async () => undefined);

    const { rerender } = render(
      <SpaceAccess
        worker={worker}
        access={{
          spaces: SPACES,
          space: SPACES[0],
          onChange: vi.fn(),
          grants: { value: undefined, retry: vi.fn() },
          onSetGrant,
        }}
      />,
    );

    expect(screen.queryByRole("button", { name: /Change General access/i })).toBeNull();
    expect(screen.getByText("Collaborate")).toBeTruthy();

    rerender(
      <SpaceAccess
        worker={worker}
        access={{
          spaces: SPACES,
          space: SPACES[1],
          onChange: vi.fn(),
          grants: { value: { spaceId: "ops", grants: [] }, retry: vi.fn() },
        }}
      />,
    );

    expect(screen.queryByRole("button", { name: /Change Ops access/i })).toBeNull();
    expect(screen.getByText("No grant")).toBeTruthy();
  });

  it("stops at an explicit retry when a grant response belongs to another Space", () => {
    render(
      <SpaceAccess
        worker={makeWorker("w_ops", { name: "ops-runner" })}
        access={{
          spaces: SPACES,
          space: SPACES[1],
          onChange: vi.fn(),
          grants: { value: { spaceId: "other", grants: [] }, retry: vi.fn() },
        }}
      />,
    );
    expect(screen.queryByText("Checking…")).toBeNull();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("Space grants unavailable.");
  });
});
