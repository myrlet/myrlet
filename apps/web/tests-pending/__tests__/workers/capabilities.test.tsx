/**
 * Admin Capabilities settings: list, add, remove, and the exact `409` wording for a
 * capability an unfinished Task still requires.
 */

import "@testing-library/jest-dom/vitest";

import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { Capability } from "../../api/types";
import { jsonResponse, stubFetch } from "../support/hub";
import {
  appBar,
  connectWorkspace,
  installWorkspaceHub,
  resetWorkspaceTest,
} from "../support/workspace";

interface Call {
  method: string;
  path: string;
  body: unknown;
}

beforeEach(installWorkspaceHub);
afterEach(resetWorkspaceTest);

describe("Capabilities settings page", () => {
  let list: Capability[];
  let calls: Call[];
  /** When set, the next DELETE returns this refusal. */
  let deleteConflictMessage: string | null;

  beforeEach(() => {
    list = [
      { name: "docker", description: "Docker is available", createdAtMs: 1 },
      { name: "gpu", description: "A CUDA GPU is present", createdAtMs: 2 },
    ];
    calls = [];
    deleteConflictMessage = null;
    stubFetch((url, init) => {
      const path = url.replace(/^https?:\/\/[^/]+/, "");
      const method = init.method ?? "GET";
      const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
      calls.push({ method, path, body });
      if (path.startsWith("/v1/events")) {
        return new Response(
          new ReadableStream<Uint8Array>({
            start() {
              // never enqueues or closes: a live stream with no news
            },
          }),
          { status: 200, headers: { "Content-Type": "text/event-stream" } },
        );
      }
      if (path.startsWith("/v1/snapshot")) {
        return jsonResponse({
          schemaVersion: "myrlet.snapshot/v1",
          generatedAtMs: 1,
          eventCursor: 1,
          tasksTruncated: false,
          totalTasks: 0,
          workers: [],
          tasks: [],
        });
      }
      if (path.startsWith("/v1/settings/security-trust")) {
        return jsonResponse({ requireWorkerApproval: true });
      }
      if (path === "/v1/capabilities" && method === "GET") {
        return jsonResponse({ capabilities: list });
      }
      if (path === "/v1/capabilities" && method === "POST") {
        if (list.some((entry) => entry.name === body.name)) {
          return jsonResponse(
            { error: "Conflict", message: "A capability with this name already exists." },
            409,
          );
        }
        const created: Capability = { ...body, createdAtMs: 3 };
        list = [...list, created];
        return jsonResponse({ capability: created });
      }
      const deleteMatch = /^\/v1\/capabilities\/([^/]+)$/.exec(path);
      if (deleteMatch !== null && method === "DELETE") {
        const name = decodeURIComponent(deleteMatch[1]);
        if (deleteConflictMessage !== null) {
          return jsonResponse(
            { error: "Conflict", message: deleteConflictMessage },
            409,
          );
        }
        list = list.filter((entry) => entry.name !== name);
        return jsonResponse({ name, removed: true });
      }
      return jsonResponse({ error: "NotFound", message: "Not found." }, 404);
    });
  });

  async function openCapabilities(): Promise<HTMLElement> {
    await connectWorkspace();
    fireEvent.click(within(appBar()).getByRole("button", { name: /settings and theme/i }));
    const settings = await screen.findByRole("menu", { name: /settings/i });
    fireEvent.click(within(settings).getByRole("menuitem", { name: /capabilities/i }));
    return screen.findByRole("dialog", { name: /capabilities/i });
  }

  it("lists the Admin-managed capabilities", async () => {
    const dialog = await openCapabilities();
    await waitFor(() => expect(within(dialog).getByText("gpu")).toBeInTheDocument());
    expect(within(dialog).getByText("Docker is available")).toBeInTheDocument();
    const gpuRow = within(dialog).getByText("gpu").closest("li");
    expect(gpuRow).not.toBeNull();
    expect(
      within(gpuRow as HTMLElement).getByText(/^Added /).getAttribute("title"),
    ).toMatch(/^Added \d{4}-\d{2}-\d{2}/);
    expect(calls.some((call) => call.method === "GET" && call.path === "/v1/capabilities")).toBe(
      true,
    );
  });

  it("keeps one stable list frame from loading to loaded", async () => {
    await connectWorkspace();
    fireEvent.click(screen.getByRole("button", { name: /settings and theme/i }));
    fireEvent.click(await screen.findByRole("menuitem", { name: /capabilities/i }));
    const dialog = await screen.findByRole("dialog", { name: /capabilities/i });
    // The same `.capability-rows` frame is used for the loading skeleton and the
    // loaded list, so the dialog never changes height when the read resolves.
    const list = await within(dialog).findByRole("list", { name: /listed capabilities/i });
    expect(list).toHaveClass("capability-rows");
    expect(dialog.querySelector(".capability-rows-skeleton")).toBeNull();
  });

  it("adds a capability and re-reads the list", async () => {
    const dialog = await openCapabilities();
    const form = within(dialog).getByRole("form", { name: /add a capability/i });

    fireEvent.change(within(form).getByLabelText(/^Name/), {
      target: { value: "xcode" },
    });
    fireEvent.change(within(form).getByLabelText(/^Description/), {
      target: { value: "Xcode is installed" },
    });
    fireEvent.click(within(form).getByRole("button", { name: /add capability/i }));

    await waitFor(() => {
      const post = calls.find(
        (call) => call.method === "POST" && call.path === "/v1/capabilities",
      );
      expect(post?.body).toEqual({ name: "xcode", description: "Xcode is installed" });
    });
    await waitFor(() => expect(within(dialog).getByText("xcode")).toBeInTheDocument());
  });

  it("refuses to submit a capability without a description", async () => {
    const dialog = await openCapabilities();
    const form = within(dialog).getByRole("form", { name: /add a capability/i });
    fireEvent.change(within(form).getByLabelText(/^Name/), {
      target: { value: "xcode" },
    });
    fireEvent.click(within(form).getByRole("button", { name: /add capability/i }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      /needs both a name and a description/i,
    );
    expect(calls.some((call) => call.method === "POST")).toBe(false);
  });

  it("removes a capability after the Hub accepts it", async () => {
    const dialog = await openCapabilities();
    await waitFor(() => expect(within(dialog).getByText("gpu")).toBeInTheDocument());

    fireEvent.click(within(dialog).getByRole("button", { name: /remove capability gpu/i }));
    await waitFor(() => {
      expect(
        calls.some(
          (call) => call.method === "DELETE" && call.path === "/v1/capabilities/gpu",
        ),
      ).toBe(true);
    });
    await waitFor(() => expect(within(dialog).queryByText("gpu")).toBeNull());
  });

  it("states clearly why a capability cannot be removed while a Task still requires it", async () => {
    deleteConflictMessage = "A Task still requires this capability.";
    const dialog = await openCapabilities();
    await waitFor(() => expect(within(dialog).getByText("gpu")).toBeInTheDocument());

    fireEvent.click(within(dialog).getByRole("button", { name: /remove capability gpu/i }));
    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent(
      /A Task that has not finished still requires this capability/i,
    );
    // The row stays: the Hub refused it and nothing was removed locally.
    expect(within(dialog).getByText("gpu")).toBeInTheDocument();
  });
});
