/** Exercise the application across a native form navigation; only the Hub HTTP boundary is stubbed. */
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import App from "./App";
import { useWorkspaceStore } from "./state/useWorkspaceStore";
import { makeSnapshot } from "./test/fixtures";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useWorkspaceStore.getState().resetWorkspaceUi();
  window.history.replaceState(null, "", "/");
  window.sessionStorage.clear();
  window.localStorage.clear();
});

it("retries a failed session read without submitting the login form", async () => {
  let retry = false;
  const paths: string[] = [];
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    const path = new URL(url).pathname;
    paths.push(`${init.method ?? "GET"} ${path}`);
    if (retry) return new Response(null, { status: 401 });
    if (path === "/v1/events") return new Response(new ReadableStream({
      start(controller) { init.signal?.addEventListener("abort", () => controller.close()); },
    }));
    if (path === "/v1/snapshot") return Response.json({ error: "Unavailable" }, { status: 503 });
    return Response.json({ requireWorkerApproval: true });
  });
  render(<App />);
  expect(await screen.findByRole("heading", { name: "Could not restore the Hub session" })).toBeTruthy();
  retry = true;
  paths.length = 0;
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  const field = await screen.findByLabelText("Web Admin Token or passphrase");
  expect(paths).toEqual(["GET /v1/events"]);
  expect(document.activeElement).toBe(field);
  expect(screen.queryByRole("alert")).toBeNull();
});

it("returns from login to a shared board, reviews a conflict and prompt chain, then answers a decision", async () => {
  const task = makeSnapshot("origin", { title: "Release checklist", status: "finished", finishedAtMs: 2 });
  const message = {
    id: "question", senderWorkerId: "builder", taskId: task.id, createdAtMs: 3, readAtMs: null,
    markdown: "Which checklist?", decision: { choices: [{ id: "review", label: "Review the update" }] },
  };
  const prompts = [
    { id: "hub", name: "myrlet", text: "Check the handoff." },
    { id: "space:general", name: "general", text: "Check the release." },
  ];
  const board = { id: "space:general:board", spaceId: "general", revision: 1, markdown: "Original board" };
  const writes: { path: string; body: unknown; key: string | null }[] = [];
  const answered = { ...message, answer: {
    choiceId: "review", answeredBy: { kind: "admin" }, answeredAtMs: 5,
    appendResult: { operation: "append", requestId: "inbox_question", taskId: task.id,
      outcome: "rejected", reason: "taskNotLive", startsRound: false },
  } };
  let inbox = message;
  let signedIn = false;
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    const path = decodeURIComponent(new URL(url).pathname);
    if (!signedIn) return new Response(null, { status: 401 });
    if (init.body) writes.push({ path, body: JSON.parse(String(init.body)), key: new Headers(init.headers).get("Idempotency-Key") });
    switch (path) {
      case "/v1/events": return new Response(new ReadableStream({
        start(controller) { init.signal?.addEventListener("abort", () => controller.close()); },
      }));
      case "/v1/snapshot": return Response.json({ tasks: [task], workers: [], totalTasks: 1, tasksTruncated: false, generatedAtMs: 4 });
      case "/v1/settings/security-trust": return Response.json({ requireWorkerApproval: true });
      case "/v1/spaces": return Response.json({ spaces: [{ id: "general", name: "General" }] });
      case "/v1/capabilities": return Response.json({ capabilities: [] });
      case "/v1/inbox": return Response.json({ messages: [inbox], nextCursor: null });
      case "/v1/inbox/summary": return Response.json({ tasks: [], nextCursor: null });
      case "/v1/inbox/question/answer":
        inbox = answered;
        return Response.json(inbox);
      case "/v1/prompts": return Response.json({ prompts: prompts.map(({ id, name, text }) => ({ id, name, byteLength: text.length })) });
      case "/v1/prompts/hub": return Response.json(prompts[0]);
      case "/v1/prompts/space:general": return Response.json(prompts[1]);
      case "/v1/documents/space:general:board":
        if (init.method === "PUT") {
          board.revision++;
          board.markdown = "Concurrent update";
          return Response.json({ error: "Conflict", revision: board.revision }, { status: 409 });
        }
        return Response.json(board);
      default: return Response.json({ error: "NotFound" }, { status: 404 });
    }
  });

  window.history.replaceState(null, "", "/?space=general&panel=documents&unrelated=ignored");
  const gate = render(<App />);
  const form = (await screen.findByRole("button", { name: "Sign in" })).closest("form")!;
  expect(form.getAttribute("action")).toBe("/v1/auth/web/login");
  expect(form.method).toBe("post");
  fireEvent.submit(form);
  gate.unmount();
  // The Hub actually sends a 303 to /, not a signed-in query marker.
  signedIn = true;
  window.history.replaceState(null, "", "/");
  render(<App />);
  const click = async (name: string | RegExp) => fireEvent.click(await screen.findByRole("button", { name }));
  // Cold restore crosses both the workspace and the linked reader boundaries.
  await screen.findByText("Original board", {}, { timeout: 5000 });
  expect(window.location.search).toBe("?space=general&panel=documents");
  await click("Edit");
  const editor = screen.getByRole("textbox", { name: "Edit space:general:board" });
  fireEvent.change(editor, { target: { value: "Operator draft" } });
  expect(screen.getByRole("region", { name: "Board & Memory" }).contains(editor)).toBe(true);
  await click("Save rev 2");
  const diff = await screen.findByLabelText("Conflict diff against Hub rev 2");
  expect(diff.textContent).toContain("− Concurrent update");
  expect(diff.textContent).toContain("+ Operator draft");
  expect(screen.getByDisplayValue("Operator draft")).toBe(editor);
  await click("Discard & reload");
  await screen.findByText("Concurrent update");
  await click("Back");

  await click("Settings and theme");
  fireEvent.click(await screen.findByRole("menuitem", { name: "Prompts" }));
  await click(/General · general Configured/);
  await screen.findByText("Check the release.");
  await click("Effective preview");
  const preview = screen.getByRole("main", { name: "Prompt preview" });
  await within(preview).findByText("Check the handoff.");
  expect(preview.textContent).toMatch(/Check the handoff\..*Check the release\./);
  await click("Close Prompts");

  await click("Inbox");
  await click(/Which checklist/);
  fireEvent.click(await screen.findByRole("radio", { name: "Review the update" }));
  await click("Review");
  await click("Confirm");
  const receipt = await screen.findByRole("region", { name: "Recorded answer" });
  expect(receipt.textContent).toContain("Review the update");
  expect(within(receipt).getByText("Delivery").nextElementSibling?.textContent).toBe("Append rejected");
  expect(within(receipt).getByText("Reason").nextElementSibling?.textContent).toBe("taskNotLive");
  expect(within(receipt).getByText("Starts round").nextElementSibling?.textContent).toBe("No");
  expect(within(receipt).getByText("Request").nextElementSibling?.textContent).toBe("inbox_question");
  expect(writes).toEqual([
    { path: "/v1/documents/space:general:board", body: { expectedRevision: 1, markdown: "Operator draft" }, key: null },
    { path: "/v1/inbox/question/answer", body: { choiceId: "review" }, key: expect.stringMatching(/.+/) },
  ]);
});
