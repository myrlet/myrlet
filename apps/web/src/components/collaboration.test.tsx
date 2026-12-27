import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createRef } from "react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { DocumentRecord, RoleRecord, SpaceMessage } from "../api/types";
import { makeSnapshot, makeWorker } from "../test/fixtures";
import { selectTaskPresentation } from "../model/taskPresentation";
import ResultMarkdown from "./ResultMarkdown";
import { TaskCard } from "./TaskCard";
import { DispatchProvider } from "../state/DispatchContext";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import { buildTaskRelationIndex } from "../model/taskRelations";
import { RolesModal } from "./roles/RolesModal";
import { SchedulesModal } from "./schedules/SchedulesModal";
import { DocumentsModal } from "./documents/DocumentsModal";
import { useSpaceFeed } from "../state/useSpaceFeed";
import { SpaceChatWorkbench } from "./chat/SpaceChatWorkbench";
import { WorkspaceDrawer } from "./workspace/WorkspaceDrawer";

afterEach(cleanup);

describe("Hub collaboration UI (#402 Documents, #403 Roles & Handles, #404 Space Chat)", () => {
  it("shows readable @handle on TaskCard when present", () => {
    const task = makeSnapshot("t-handle", { title: "Review PR", status: "running", handle: "ui-review" });
    const view = render(<TaskCard presentation={selectTaskPresentation(task)} />);
    expect(view.container.querySelector(".triage-handle")?.textContent).toBe("@ui-review");
  });

  it("lists read-only Role blueprints in RolesModal", async () => {
    const role: RoleRecord = {
      name: "web-reviewer",
      description: "Frontend code review blueprint",
      promptKey: "review-checklist",
      spaceId: "myrlet",
      tags: ["web"],
      routing: { requiredCapabilities: ["node"], preferredExecutorKind: "claude", preferredWorkerId: "studio-a" },
      execution: { preferredModel: "claude-sonnet-4", completionPolicy: "manual", timeoutSeconds: null },
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
    };
    const clientRef = { current: { listRoles: vi.fn().mockResolvedValue({ roles: [role] }) } as unknown as HubClient };
    const copy = vi.fn();
    const view = render(
      <RolesModal
        clientRef={clientRef}
        onClose={vi.fn()}
        onCopyText={copy}
      />,
    );

    await waitFor(() => expect(view.getByText("Frontend code review blueprint")).toBeTruthy());
    expect(view.getByText("role:web-reviewer")).toBeTruthy();
    expect(view.getByText("Hard constraints").parentElement?.textContent).toContain("node");
    expect(view.getByText("Soft preferences").parentElement?.textContent).toContain("studio-a");
    expect(view.getByText("Soft preferences").parentElement?.textContent).toContain("claude");
    expect(view.getByText("Execution hints").parentElement?.textContent).toContain("claude-sonnet-4");

    expect(view.queryByText(/New Role|Edit|Delete/)).toBeNull();
    fireEvent.click(view.getByLabelText("Copy submit command"));
    expect(copy).toHaveBeenCalledWith("Role submit command", expect.stringContaining("myrlet submit --role web-reviewer"));
  });

  it("keeps the settings dialog open through retry and switches the selected role details", async () => {
    const role = { name: "review", tags: [], routing: {}, execution: {}, updatedAtMs: 0 };
    const listRoles = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValue({
      roles: [role, { ...role, name: "build", spaceId: "release" }],
    });
    const onClose = vi.fn();
    const view = render(<RolesModal clientRef={{ current: { listRoles } as unknown as HubClient }}
      onClose={onClose} onCopyText={vi.fn()} />);
    fireEvent.click(await view.findByRole("button", { name: "Retry" }));
    fireEvent.click(await view.findByRole("button", { name: /build release/ }));
    expect(view.getByRole("heading", { level: 3 }).textContent).toBe("build");
    expect(view.getByText("Default Space").nextElementSibling?.textContent).toBe("release");
    fireEvent.click(view.getByRole("button", { name: "Close Roles" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("loads Space Board and surfaces 409 optimistic-lock conflict in DocumentsModal", async () => {
    const board: DocumentRecord = {
      id: "space:myrlet:board",
      spaceId: "myrlet",
      markdown: "# Myrlet Board\n\n- Ship UI",
      revision: 3,
      updatedBy: { kind: "admin" },
      updatedAtMs: 1_700_000_000_000,
    };
    const client = {
      getDocument: vi.fn().mockResolvedValue(board),
      putDocument: vi.fn().mockRejectedValue(new HubApiError(409, "Conflict", "Stale revision", { revision: 4 })),
      listDocumentRevisions: vi.fn().mockResolvedValue({ revisions: [] }),
    } as unknown as HubClient;

    const view = render(
      <DocumentsModal
        clientRef={{ current: client }}
        spaceId="myrlet"
        workers={[]}
        canManage
        onClose={vi.fn()}
        onCopyText={vi.fn()}
      />,
    );

    await view.findByText("Revision 3");
    expect(view.getByText("Updated by Admin")).toBeTruthy();
    fireEvent.click(view.getByText("Edit"));
    expect(view.queryByText("Unsaved changes")).toBeNull();
    fireEvent.change(view.getByLabelText("Edit space:myrlet:board"), { target: { value: "# Updated" } });
    expect(view.getByText("Unsaved changes")).toBeTruthy();
    fireEvent.click(view.getByText("Preview"));
    expect(view.getByText("Unsaved changes")).toBeTruthy();
    fireEvent.click(view.getByText("Save rev 4"));

    await waitFor(() => expect(view.getByText(/Revision conflict.*rev 4/i)).toBeTruthy());
    expect(view.getByText("Unsaved changes")).toBeTruthy();
    expect(view.getByText("Copy draft")).toBeTruthy();
  });

  it("guards a dirty Board draft before closing the view", async () => {
    const board: DocumentRecord = {
      id: "space:myrlet:board", spaceId: "myrlet", markdown: "# Board", revision: 1,
      updatedBy: { kind: "admin" }, updatedAtMs: 1_700_000_000_000,
    };
    const onClose = vi.fn();
    const client = { getDocument: vi.fn().mockResolvedValue(board) } as unknown as HubClient;
    const view = render(
      <DocumentsModal clientRef={{ current: client }} spaceId="myrlet" workers={[]} canManage
        onClose={onClose} onCopyText={vi.fn()} />,
    );
    await view.findByText("Revision 1");
    fireEvent.click(view.getByText("Edit"));
    fireEvent.change(view.getByLabelText("Edit space:myrlet:board"), { target: { value: "# Draft" } });
    fireEvent.click(view.getByRole("button", { name: "Close workbench" }));
    expect(onClose).not.toHaveBeenCalled();
    expect(view.getByText("Discard unsaved changes?")).toBeTruthy();
    fireEvent.click(view.getByRole("button", { name: "Keep editing" }));
    expect(view.queryByText("Discard unsaved changes?")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Close workbench" }));
    fireEvent.click(view.getByRole("button", { name: "Discard & close" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("navigates one full-width Board reader using rendered sections and shows the saved author", async () => {
    const board: DocumentRecord = {
      id: "space:myrlet:board", spaceId: "myrlet", revision: 5,
      markdown: "# Board\n\n## Work\n\n> ## Quote\n\n## Checks",
      updatedBy: { kind: "worker", workerId: "dev" }, updatedAtMs: 0,
    };
    const client = { getDocument: vi.fn().mockResolvedValue(board) } as unknown as HubClient;
    const view = render(<DocumentsModal clientRef={{ current: client }} spaceId="myrlet"
      workers={[makeWorker("dev", { name: "Studio" })]} canManage={false} onClose={vi.fn()} onCopyText={vi.fn()} />);
    await view.findByText("Updated by Studio");
    expect(view.container.querySelector(".docs-meta time")?.getAttribute("title")).toBeTruthy();
    const drawer = view.getByRole("dialog", { name: "Board & Memory" });
    expect(drawer).toBeTruthy();
    fireEvent.click(within(drawer).getByRole("button", { name: "Expand fullscreen" }));
    const panel = view.getByRole("region", { name: "Board & Memory" });
    expect(view.queryByRole("dialog")).toBeNull();
    expect(view.container.querySelectorAll(".docs-reader")).toHaveLength(1);
    fireEvent.click(await within(panel).findByRole("button", { name: "Document outline" }));
    const menu = await view.findByRole("menu", { name: "Document outline" });
    expect(within(menu).getAllByRole("menuitem").map(item => item.textContent))
      .toEqual(["Top of document", "Work", "Checks"]);
    const checks = within(panel).getByRole("heading", { name: "Checks" });
    checks.scrollIntoView = vi.fn();
    fireEvent.click(within(menu).getByText("Checks"));
    await waitFor(() => expect(document.activeElement).toBe(checks));
    expect(checks.scrollIntoView).toHaveBeenCalledWith({ block: "start" });
  });

  it("keeps Board reading and editing scroll positions when switching modes", async () => {
    const board: DocumentRecord = {
      id: "space:myrlet:board",
      spaceId: "myrlet",
      markdown: `# Board\n\n${"Long line\n".repeat(40)}`,
      revision: 3,
      updatedBy: { kind: "admin" },
      updatedAtMs: 1_700_000_000_000,
    };
    const client = {
      getDocument: vi.fn().mockResolvedValue(board),
      listDocumentRevisions: vi.fn().mockResolvedValue({ revisions: [] }),
    } as unknown as HubClient;
    const view = render(
      <DocumentsModal
        clientRef={{ current: client }}
        spaceId="myrlet"
        workers={[]}
        canManage
        onClose={vi.fn()}
        onCopyText={vi.fn()}
      />,
    );
    await waitFor(() => expect(view.container.querySelector(".docs-reader")).toBeTruthy());
    const reading = view.container.querySelector(".docs-reader") as HTMLDivElement;
    Object.defineProperty(reading, "scrollTop", { configurable: true, writable: true, value: 240 });
    fireEvent.scroll(reading);
    expect(reading.scrollTop).toBe(240);
    fireEvent.click(view.getByText("Edit"));
    const editor = await view.findByRole("textbox", { name: "Edit space:myrlet:board" });
    expect((editor as HTMLTextAreaElement).scrollTop).toBe(240);
    Object.defineProperty(editor, "scrollTop", { configurable: true, writable: true, value: 140 });
    fireEvent.scroll(editor);
    fireEvent.click(view.getByText("Preview"));
    const preview = view.container.querySelector(".docs-reader") as HTMLDivElement;
    expect(preview.scrollTop).toBe(140);
    fireEvent.click(view.getByText("Cancel"));
    expect(view.container.querySelector(".docs-reader")?.scrollTop).toBe(240);
  });

  it("renders Space Chat messages with deliveries, guards @all, and posts with Idempotency-Key", async () => {
    const msg: SpaceMessage = {
      id: "msg-1",
      spaceId: "myrlet",
      senderKind: "task",
      senderWorkerId: "w1",
      taskId: "task-a",
      markdown: `[review-requested] https://github.com/example/repo/pull/43 head ${"abcdef01".repeat(5)} Ready for review @owner`,
      createdAtMs: 1_700_000_000_000,
      mentions: ["owner"],
      deliveries: [{ target: "owner", outcome: "inbox" }],
      inInbox: true,
      visibility: "space",
    };
    const posted: SpaceMessage = {
      id: "msg-2",
      spaceId: "myrlet",
      senderKind: "admin",
      markdown: "@ui-review please check dark mode",
      createdAtMs: 1_700_000_005_000,
      mentions: ["ui-review"],
      deliveries: [{ target: "ui-review", outcome: "appended", requestId: "chat_msg-2_task-a" }],
      inInbox: false,
      visibility: "space",
    };
    const attention: SpaceMessage = {
      ...posted,
      id: "msg-3",
      mentions: ["owner"],
      markdown: "@owner please review",
      deliveries: [{ target: "owner", outcome: "attention" }],
    };
    const postSpaceMessage = vi.fn().mockResolvedValue(posted);
    const client = {
      listSpaceMessages: vi.fn().mockResolvedValue({ messages: [msg, attention], nextCursor: null }),
      postSpaceMessage,
    } as unknown as HubClient;

    const copy = vi.fn();
    function Chat() {
      const feed = useSpaceFeed(client, "myrlet", true, 0, true);
      return <SpaceChatWorkbench onCopyText={copy} clientRef={{ current: client }} spaceId="myrlet" feed={feed}
        workers={[makeWorker("w1", { name: "Mac mini" })]}
        canPost
        fallbackRef={createRef<HTMLButtonElement>()}
        onOpenTask={vi.fn()}
        onOpenInbox={vi.fn()}
        onClose={vi.fn()}
      />;
    }
    const view = render(<Chat />);
    await waitFor(() => expect(view.getByText(/Ready for review/)).toBeTruthy());
    expect(view.getByText(/In Inbox/)).toBeTruthy();
    expect(view.getByText("attention")).toBeTruthy();
    expect(view.getByText("PR #43").getAttribute("href")).toBe("https://github.com/example/repo/pull/43");
    expect(view.getByText("Review Requested")).toBeTruthy();
    fireEvent.click(view.getByText("abcdef0"));
    expect(copy).toHaveBeenCalledWith("commit SHA", "abcdef01".repeat(5));

    const textarea = view.getByLabelText("Message myrlet");
    fireEvent.change(textarea, { target: { value: "Hello @all" } });
    expect(view.getByText(/@all is disabled/i)).toBeTruthy();

    fireEvent.change(textarea, { target: { value: "@ui-review please check dark mode" } });
    expect(view.getByText(/1\/5 mentions · May wake Tasks/)).toBeTruthy();
    fireEvent.click(view.getByText("Send"));

    await waitFor(() => expect(postSpaceMessage).toHaveBeenCalledWith(
      "myrlet",
      { markdown: "@ui-review please check dark mode" },
      expect.stringMatching(/^web-chat-/),
    ));
    await waitFor(() => expect(view.getByText("appended")).toBeTruthy());
  });

  it("offers a return-to-latest action when new Space Chat messages arrive off the live edge", async () => {
    const first: SpaceMessage = {
      id: "msg-old",
      spaceId: "myrlet",
      senderKind: "admin",
      markdown: "Older message",
      createdAtMs: 1_700_000_000_000,
      mentions: [],
      deliveries: [],
      inInbox: false,
      visibility: "space",
    };
    const newer = { ...first, id: "msg-new", markdown: "New message", createdAtMs: first.createdAtMs + 1_000 };
    const client = {
      listSpaceMessages: vi.fn().mockResolvedValue({ messages: [first], nextCursor: null }),
    } as unknown as HubClient;
    let merge: ((rows: SpaceMessage[]) => void) | undefined;
    function Chat() {
      const feed = useSpaceFeed(client, "myrlet", true, 0, true);
      merge = feed.merge;
      return <SpaceChatWorkbench onCopyText={vi.fn()} clientRef={{ current: client }} spaceId="myrlet" feed={feed}
        workers={[]} canPost={false} fallbackRef={createRef<HTMLButtonElement>()} onOpenTask={vi.fn()} onClose={vi.fn()} />;
    }
    const view = render(<Chat />);
    await waitFor(() => expect(view.getByText("Older message")).toBeTruthy());
    const log = view.getByRole("log");
    Object.defineProperty(log, "scrollHeight", { configurable: true, value: 600 });
    Object.defineProperty(log, "clientHeight", { configurable: true, value: 200 });
    Object.defineProperty(log, "scrollTop", { configurable: true, writable: true, value: 0 });
    fireEvent.scroll(log);
    act(() => merge?.([first, newer]));
    await waitFor(() => expect(view.getByRole("button", { name: /1 new message.*Jump to latest/i })).toBeTruthy());
    fireEvent.click(view.getByRole("button", { name: /Jump to latest/i }));
    expect(view.queryByRole("button", { name: /Jump to latest/i })).toBeNull();
    expect(log.scrollTop).toBe(600);
  });

  it("renders clickable Decision and Unread Inbox pills on TaskCard", () => {
    const onOpenInboxForTask = vi.fn();
    const task = makeSnapshot("t-inbox", { title: "Needs input", status: "idle" });
    const summary = new Map([["t-inbox", { taskId: "t-inbox", pendingDecisionCount: 1, unreadNoticeCount: 2 }]]);
    const view = render(
      <TaskCardFactsProvider
        tasks={[task]}
        graph={buildTaskRelationIndex([task])}
        workers={[]}
        selected={null}
        client={null}
        inboxSummaryByTask={summary}
        onOpenInboxForTask={onOpenInboxForTask}
      >
        <TaskCard presentation={selectTaskPresentation(task)} />
      </TaskCardFactsProvider>,
    );
    fireEvent.click(view.getByLabelText(/Open 1 pending decision in Inbox/i));
    fireEvent.click(view.getByLabelText(/Open 2 unread Inbox notices/i));
    expect(onOpenInboxForTask).toHaveBeenCalledTimes(2);
    expect(onOpenInboxForTask).toHaveBeenCalledWith("t-inbox");
  });

  it("monitors standalone Schedules read-only and points authoring to the CLI/Owner Agent", async () => {
    const sched = {
      id: "sched-1",
      name: "Nightly audit",
      enabled: true,
      nextTriggerAtMs: 1_700_003_600_000,
      repeatEverySeconds: 86400,
      createdByWorkerId: null,
      createdAtMs: 1_700_000_000_000,
      updatedAtMs: 1_700_000_000_000,
      definition: { title: "Audit", prompt: "Check logs", spaceId: "myrlet" },
    };
    const client = {
      listSchedules: vi.fn().mockResolvedValue({ schedules: [sched] }),
    } as unknown as HubClient;
    const copy = vi.fn();

    const view = render(
      <SchedulesModal
        clientRef={{ current: client }}
        onClose={vi.fn()}
        onCopyText={copy}
      />,
    );

    await waitFor(() => expect(view.getAllByText("Nightly audit").length).toBeGreaterThan(0));
    expect(view.getByText(/Read-only monitoring/)).toBeTruthy();
    expect(document.querySelector("select")).toBeNull();
    expect(view.queryByRole("button", { name: /New Schedule|Create Schedule|Pause|Resume|Delete/ })).toBeNull();
    expect(document.body.textContent).toContain(
      "myrlet update schedule:sched-1 --schedule-enabled false",
    );
    expect(document.body.textContent).toContain("myrlet delete schedule:sched-1");
    fireEvent.click(view.getByRole("button", { name: "Copy pause command" }));
    expect(copy).toHaveBeenCalledWith(
      "Pause Schedule command",
      "myrlet update schedule:sched-1 --schedule-enabled false",
    );
    fireEvent.click(view.getByRole("button", { name: "Copy delete command" }));
    expect(copy).toHaveBeenCalledWith(
      "Delete Schedule command",
      "myrlet delete schedule:sched-1",
    );
  });

  it("shows a complete create command in the empty Schedules state", async () => {
    const client = {
      listSchedules: vi.fn().mockResolvedValue({ schedules: [] }),
    } as unknown as HubClient;
    const copy = vi.fn();

    const view = render(
      <SchedulesModal
        clientRef={{ current: client }}
        onClose={vi.fn()}
        onCopyText={copy}
      />,
    );

    await waitFor(() => expect(view.getByText(/No standalone Schedules configured/)).toBeTruthy());
    const command = 'myrlet create schedule --name "Nightly audit" --file task.json --next-trigger-at-ms "<ms>"';
    expect(view.getByText(command)).toBeTruthy();
    expect(view.queryByText(/--idempotency-key <key>/)).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Copy Schedule command" }));
    expect(copy).toHaveBeenCalledWith("Schedule command", command);
  });
});

it("shows unavailable 404 surfaces without local stand-ins or write controls", async () => {
  const missing = new HubApiError(404, "NotFound", "Missing");
  const client = {
    listRoles: vi.fn().mockRejectedValue(missing),
    listSpaceMessages: vi.fn().mockRejectedValue(missing),
    getDocument: vi.fn().mockRejectedValue(missing),
  } as unknown as HubClient;
  function Chat() {
    const feed = useSpaceFeed(client, "myrlet", true, 0, true);
    return <SpaceChatWorkbench onCopyText={vi.fn()} clientRef={{current: client}} spaceId="myrlet" workers={[]} canPost feed={feed}
      fallbackRef={createRef()} onOpenTask={vi.fn()} onClose={vi.fn()} />;
  }
  const view = render(<Chat />);
  expect(await view.findByText(/Space Chat is unavailable/)).toBeTruthy();
  expect(view.queryByRole("textbox")).toBeNull();
  view.rerender(<DocumentsModal clientRef={{current: client}} spaceId="myrlet" workers={[]} canManage onClose={vi.fn()} onCopyText={vi.fn()} />);
  expect(await view.findByText(/document is unavailable/)).toBeTruthy();
  expect(view.queryByText("Edit")).toBeNull();
  view.rerender(<RolesModal clientRef={{current: client}} onClose={vi.fn()} onCopyText={vi.fn()} />);
  expect(await view.findByText(/Roles are unavailable/)).toBeTruthy();
  expect(view.queryByText(/New Role|Create first/)).toBeNull();
});

it("shows revision changes in one reader and restores only through an explicit revision-checked save", async () => {
  const current = { id: "space:x:board", spaceId: "x", revision: 3, markdown: "# Project\nnew", updatedAtMs: 12, updatedBy: null };
  const prior = { revision: 2, markdown: "# Project\nold", savedAtMs: 11, updatedBy: null };
  const putDocument = vi.fn().mockResolvedValue({ ...current, revision: 4, markdown: prior.markdown });
  const client = { getDocument: vi.fn().mockResolvedValue(current), putDocument,
    listDocumentRevisions: vi.fn().mockResolvedValue({ revisions: [prior, { ...prior, revision: 1, markdown: "initial" }] }) } as unknown as HubClient;
  const view = render(<DocumentsModal clientRef={{ current: client }} spaceId="x" workers={[]} canManage onClose={vi.fn()} onCopyText={vi.fn()} />);
  fireEvent.click(await view.findByText("Revisions"));
  const diff = await view.findByLabelText("Changes from prior revision to current");
  expect(diff.textContent).toContain("− old\n+ new");
  const list = within(view.getByRole("list", { name: "Prior revisions" }));
  expect(list.getAllByRole("button")).toHaveLength(2);
  fireEvent.click(list.getByRole("button", { name: "Compare revision 1 with revision 3" }));
  expect(view.getByLabelText("Changes from prior revision to current").textContent).toContain("− initial");
  fireEvent.click(list.getByRole("button", { name: "Compare revision 2 with revision 3" }));
  fireEvent.click(view.getByText("Restore as draft"));
  expect(putDocument).not.toHaveBeenCalled();
  fireEvent.click(view.getByText("Save rev 4"));
  expect(view.getByText("Saving…")).toBeTruthy();
  await view.findByText("Revision 4");
  expect(view.queryByText("Unsaved changes")).toBeNull();
  expect(putDocument).toHaveBeenCalledWith(current.id, { markdown: prior.markdown, expectedRevision: 3 });
});

it("compacts only bare GitHub references while preserving their destinations and authored labels", () => {
  const url = "https://github.com/org/repo/pull/423#pullrequestreview-777";
  const view = render(<ResultMarkdown compactGitHubLinks markdown={`${url} https://github.com/org/repo/issues/4 [design](${url}) https://example.com/org/repo/pull/8`} />);
  expect(view.getByText("PR #423 · review").getAttribute("href")).toBe(url);
  expect(view.getByText("Issue #4")).toBeTruthy();
  expect(view.getByText("design")).toBeTruthy();
  expect(view.container.querySelectorAll(".github-ref")).toHaveLength(2);
});

it("keeps narrow row labels visible only while the table overflows and leaves room for values", () => {
  let resize!: () => void;
  const disconnect = vi.fn();
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { resize = callback; }
    observe() {}
    disconnect = disconnect;
  });
  try {
    const view = render(<ResultMarkdown markdown={"| ID | Title |\n| --- | --- |\n| 1 | Build |"} />);
    const port = view.container.querySelector<HTMLElement>(".result-table-scroll")!;
    const first = view.getByRole("columnheader", { name: "ID" });
    let width = 400;
    Object.defineProperties(port, { clientWidth: { get: () => width }, scrollWidth: { value: 760 } });
    Object.defineProperty(first, "offsetWidth", { value: 140 });
    resize();
    expect(port.hasAttribute("data-frozen")).toBe(true);
    expect(port.style.scrollPaddingInlineStart).toBe("140px");
    expect(port.tabIndex).toBe(0);
    width = 300;
    resize();
    expect(port.hasAttribute("data-frozen")).toBe(false);
    expect(port.style.scrollPaddingInlineStart).toBe("");
    expect(port.tabIndex).toBe(0);
    width = 760;
    resize();
    expect(port.hasAttribute("tabindex")).toBe(false);
    expect(port.dataset.scrollEnd).toBe("true");
    view.unmount();
    expect(disconnect).toHaveBeenCalled();
  } finally {
    vi.unstubAllGlobals();
  }
});

it("searches loaded chat by PR or keyword without following incoming messages or fetching older pages", async () => {
  const first: SpaceMessage = { id: "a", spaceId: "review", senderKind: "admin", createdAtMs: 1,
    markdown: "[merged] https://github.com/org/repo/pull/423\nFirst pass", mentions: [], deliveries: [], inInbox: false, visibility: "space" };
  const second = { ...first, id: "b", createdAtMs: 2, markdown: "Second PASS" };
  const listSpaceMessages = vi.fn().mockResolvedValue({ messages: [second, first], nextCursor: "older" });
  const client = { listSpaceMessages } as unknown as HubClient;
  let merge: (rows: SpaceMessage[]) => void;
  function Chat() {
    const feed = useSpaceFeed(client, "review", true, 0, true);
    merge = feed.merge;
    return <SpaceChatWorkbench onCopyText={vi.fn()} clientRef={{ current: client }} spaceId="review" feed={feed}
      workers={[]} canPost={false} fallbackRef={createRef<HTMLButtonElement>()} onOpenTask={vi.fn()} onClose={vi.fn()} />;
  }
  const view = render(<Chat />);
  await view.findByText("Second PASS");
  const log = view.getByRole("log");
  Object.defineProperty(log, "scrollHeight", { configurable: true, value: 700 });
  Object.defineProperty(log, "clientHeight", { configurable: true, value: 200 });
  const active = () => log.querySelector('[aria-current="true"]')?.textContent;
  fireEvent.click(view.getByRole("button", { name: "Search loaded messages" }));
  const input = view.getByRole("searchbox");
  fireEvent.change(input, { target: { value: "#42" } });
  expect(view.getByText("No matches in loaded messages")).toBeTruthy();
  fireEvent.change(input, { target: { value: "#423" } });
  expect(active()).toContain("First pass");
  fireEvent.change(input, { target: { value: "pass" } });
  expect(view.getByText("1 / 2")).toBeTruthy();
  fireEvent.keyDown(input, { key: "Enter" });
  expect(active()).toContain("Second PASS");
  log.scrollTop = 490;
  fireEvent.scroll(log);
  act(() => merge([{ ...first, id: "c", createdAtMs: 3, markdown: "Another pass" }]));
  expect(log.scrollTop).toBe(490);
  expect(active()).toContain("Second PASS");
  fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
  expect(active()).toContain("First pass");
  fireEvent.change(input, { target: { value: "absent" } });
  expect(view.getByText("No matches in loaded messages")).toBeTruthy();
  expect(listSpaceMessages).toHaveBeenCalledTimes(1);
  fireEvent.keyDown(input, { key: "Escape" });
  expect(view.queryByRole("searchbox")).toBeNull();
  expect(log.scrollTop).toBe(700);
});

it("disables only the covered canvas and returns focus to the actual drawer opener", () => {
  function Surface({ open }: { open: boolean }) {
    const fallback = createRef<HTMLButtonElement>();
    return <main>
      <button ref={fallback}>Inbox</button>
      <div className="workspace-split"><div className="workspace-task-surface"><button>Decision</button></div></div>
      {open && <WorkspaceDrawer label="Inbox" header="Inbox" reader={{ task: null }} fallbackRef={fallback} onClose={vi.fn()}>Messages</WorkspaceDrawer>}
    </main>;
  }
  const width = vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(390);
  try {
    const view = render(<Surface open={false} />);
    const trigger = view.getByText("Decision");
    trigger.focus();
    view.rerender(<Surface open />);
    expect(trigger.parentElement?.inert).toBe(true);
    expect(document.activeElement).toBe(view.getByRole("dialog"));
    fireEvent.click(view.getByLabelText("Minimize Inbox"));
    expect(trigger.parentElement?.inert).toBe(false);
    fireEvent.click(view.getByLabelText("Restore Inbox"));
    expect(trigger.parentElement?.inert).toBe(true);
    view.rerender(<Surface open={false} />);
    expect(trigger.parentElement?.inert).toBe(false);
    expect(document.activeElement).toBe(trigger);
  } finally {
    width.mockRestore();
  }
});

it("returns to Settings if the desktop drawer trigger cannot take focus", () => {
  const trigger = createRef<HTMLButtonElement>();
  function Surface({ open }: { open: boolean }) {
    return <>
      <button className="workspace-settings-trigger">Settings</button>
      <button ref={trigger} disabled>Chat</button>
      {open && <WorkspaceDrawer label="Chat" header="Chat" fallbackRef={trigger} onClose={vi.fn()}>Messages</WorkspaceDrawer>}
    </>;
  }
  const view = render(<Surface open />);
  expect(document.activeElement).toBe(view.getByRole("dialog"));
  view.rerender(<Surface open={false} />);
  expect(document.activeElement).toBe(view.getByText("Settings"));
});

it.each([true, false])("dismisses immediately without capturing a dirty drawer or reduced motion (guard: %s)", guard => {
  const start = vi.fn();
  const close = vi.fn();
  const original = Object.getOwnPropertyDescriptor(document, "startViewTransition");
  Object.defineProperty(document, "startViewTransition", { configurable: true, value: start });
  vi.stubGlobal("matchMedia", () => ({ matches: guard }));
  try {
    const view = render(<WorkspaceDrawer label="Board" header="Board" guardClose={guard} onClose={close}>Draft</WorkspaceDrawer>);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(close).toHaveBeenCalledOnce();
    expect(start).not.toHaveBeenCalled();
    view.unmount();
  } finally {
    vi.unstubAllGlobals();
    if (original) Object.defineProperty(document, "startViewTransition", original);
    else Reflect.deleteProperty(document, "startViewTransition");
  }
});

it("distinguishes a disconnected chat from loading or read-only access", () => {
  function Offline() {
    const feed = useSpaceFeed(null, "general", false, 0, true);
    return <SpaceChatWorkbench clientRef={{ current: null }} spaceId="general" workers={[]} canPost={false}
      feed={feed} fallbackRef={{ current: null }} onCopyText={vi.fn()} onOpenTask={vi.fn()} onClose={vi.fn()} />;
  }
  const view = render(<Offline />);
  expect(view.getByText(/Chat updates are paused/)).toBeTruthy();
  expect(view.queryByText(/Loading Space Chat|Read only/)).toBeNull();
  expect(view.getByRole("button", { name: "Refresh Space Chat" }).hasAttribute("disabled")).toBe(true);
});

it("keeps mention navigation in the composer without stealing Shift+Tab or submitting IME input", async () => {
  const postSpaceMessage = vi.fn();
  const client = { listSpaceMessages: vi.fn().mockResolvedValue({ messages: [], nextCursor: null }), postSpaceMessage } as unknown as HubClient;
  const tasks = ["build", "review"].map(handle => makeSnapshot(handle, { handle, status: "running", spaceId: "team" }));
  const close = vi.fn();
  function Chat() {
    const feed = useSpaceFeed(client, "team", true, 0, true);
    return <DispatchProvider tasks={tasks} client={null} connected={false} byWorker={false} feed={feed} inspect={vi.fn()}>
      <SpaceChatWorkbench clientRef={{ current: client }} spaceId="team" feed={feed} canPost workers={[]}
        onCopyText={vi.fn()} fallbackRef={createRef()} onOpenTask={vi.fn()} onClose={close} />
    </DispatchProvider>;
  }
  const view = render(<Chat />);
  const input = await view.findByRole("textbox", { name: "Message team" }) as HTMLTextAreaElement;
  input.focus();
  fireEvent.change(input, { target: { value: "Hi @" } });
  const list = view.getByRole("listbox", { name: "Mention suggestions" });
  expect(fireEvent.keyDown(input, { key: "Tab", shiftKey: true })).toBe(true);
  fireEvent.keyDown(input, { key: "Enter", isComposing: true });
  fireEvent.keyDown(input, { key: "Enter", ctrlKey: true, isComposing: true });
  expect(input.value).toBe("Hi @");
  expect(postSpaceMessage).not.toHaveBeenCalled();
  expect(input.getAttribute("aria-controls")).toBe(list.id);
  fireEvent.keyDown(input, { key: "ArrowDown" });
  const selected = within(list).getByRole("option", { selected: true });
  expect(selected.textContent).toContain("@review");
  expect(input.getAttribute("aria-activedescendant")).toBe(selected.id);
  expect(document.activeElement).toBe(input);
  fireEvent.keyDown(input, { key: "Tab" });
  expect(input.value).toBe("Hi @review ");
  expect(input.hasAttribute("aria-activedescendant")).toBe(false);
  fireEvent.change(input, { target: { value: "@b" } });
  fireEvent.keyDown(input, { key: "Escape" });
  expect(view.queryByRole("listbox")).toBeNull();
  expect(close).not.toHaveBeenCalled();
  fireEvent.change(input, { target: { value: "" } });
  fireEvent.keyDown(input, { key: "Escape" });
  expect(close).toHaveBeenCalledOnce();
});
