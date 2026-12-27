import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../../api/client";
import type { RoleListResponse } from "../../api/types";
import { deferred } from "../../test/fixtures";
import { RolesModal } from "./RolesModal";

afterEach(cleanup);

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
