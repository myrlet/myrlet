import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../../api/client";
import { deferred, makeTaskRecord } from "../../test/fixtures";
import { TaskActions } from "./TaskActions";

afterEach(cleanup);

it("keeps focus in raw JSON when a pending archive fails, then allows retry", async () => {
  const archive = deferred<Blob>();
  const client = new HubClient({ baseUrl: "" });
  client.getTaskArchive = () => archive.promise;
  render(<TaskActions task={makeTaskRecord("logs")} archiveRevision={0} clientRef={{ current: client }} onCopyText={vi.fn()} />);
  const trigger = screen.getByRole("button", { name: "Task actions" });
  for (const name of ["Download archive", "Inspect raw JSON"]) {
    fireEvent.click(trigger);
    await act(async () => { fireEvent.click(screen.getByRole("menuitem", { name })); });
  }
  const copy = screen.getByRole("button", { name: "Copy JSON" });
  copy.focus();
  await act(async () => archive.reject(new Error("Unavailable")));
  expect(document.activeElement).toBe(copy);
  fireEvent.keyDown(copy, { key: "Escape" });
  expect(await screen.findByRole("button", { name: "Retry download" })).toBeTruthy();
});
