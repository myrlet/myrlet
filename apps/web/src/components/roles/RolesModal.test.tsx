import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../../api/client";
import type { RoleListResponse } from "../../api/types";
import { deferred } from "../../test/fixtures";
import { RolesModal } from "./RolesModal";

afterEach(cleanup);

it("keeps Space attribution and only lists Prompt keys that differ from their Role", async () => {
  const client = new HubClient({ baseUrl: "" });
  const role = { name: "review", promptKey: "review", spaceId: "ops", description: "", routing: {},
    execution: {}, tags: [], createdAtMs: 1, updatedAtMs: 1 };
  vi.spyOn(client, "listRoles").mockResolvedValue({ roles: [role, { ...role, name: "audit", promptKey: "security" }] });
  render(<RolesModal clientRef={{ current: client }} onClose={vi.fn()} onCopyText={vi.fn()} onInspectPrompts={vi.fn()} />);
  expect(await screen.findByRole("button", { name: "review ops" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "review" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "audit ops Prompt: security" }));
  expect(screen.getByRole("button", { name: "security" })).toBeTruthy();
});

it("can retry a missing client and cancels reads replaced by another session or dismissal", async () => {
  const old = new HubClient({ baseUrl: "" });
  const current = new HubClient({ baseUrl: "" });
  const stale = deferred<RoleListResponse>();
  const read = vi.spyOn(old, "listRoles").mockReturnValue(stale.promise);
  const next = vi.spyOn(current, "listRoles").mockResolvedValue({ roles: [] });
  const clientRef: { current: HubClient | null } = { current: null };
  const props = { clientRef, onClose: vi.fn(), onCopyText: vi.fn() };
  const view = render(<RolesModal {...props} />);
  clientRef.current = old;
  fireEvent.click(await screen.findByText("Retry"));
  clientRef.current = current;
  view.rerender(<RolesModal {...props} />);
  await screen.findByText("No Role blueprints configured yet.");
  expect(read.mock.calls[0][0]?.aborted).toBe(true);
  await act(async () => stale.reject(new Error("stale session")));
  expect(screen.queryByRole("alert")).toBeNull();
  view.unmount();
  expect(next.mock.calls[0][0]?.aborted).toBe(true);
});
