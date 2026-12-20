import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createRef } from "react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { DocumentRecord, RoleRecord, SpaceMessage } from "../api/types";
import { makeSnapshot, makeWorker } from "../test/fixtures";
import { selectTaskPresentation } from "../model/taskPresentation";
import ResultMarkdown from "./ResultMarkdown";
import { TaskCard } from "./TaskCard";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import { buildTaskRelationIndex } from "../model/taskRelations";
import { RolesModal } from "./roles/RolesModal";
import { SchedulesModal } from "./schedules/SchedulesModal";
import { DocumentsModal } from "./documents/DocumentsModal";
import { useSpaceFeed } from "../state/useSpaceFeed";
import { SpaceChatWorkbench } from "./chat/SpaceChatWorkbench";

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
      routing: { requiredCapabilities: ["node"], preferredExecutorKind: "claude", preferredWorkerId: null },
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

    expect(view.queryByText(/New Role|Edit|Delete/)).toBeNull();
    fireEvent.click(view.getByLabelText("Copy submit command"));
    expect(copy).toHaveBeenCalledWith("Role submit command", expect.stringContaining("myrlet submit --role web-reviewer"));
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

    await waitFor(() => expect(view.getByText("rev 3")).toBeTruthy());
    fireEvent.click(view.getByText("Edit"));
    fireEvent.change(view.getByLabelText("Edit space:myrlet:board"), { target: { value: "# Updated" } });
    fireEvent.click(view.getByText("Save rev 4"));

    await waitFor(() => expect(view.getByText(/Revision conflict.*rev 4/i)).toBeTruthy());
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
    const postSpaceMessage = vi.fn().mockResolvedValue(posted);
    const client = {
      listSpaceMessages: vi.fn().mockResolvedValue({ messages: [msg], nextCursor: null }),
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
    fireEvent.click(view.getByRole("button", { name: "Copy Schedule commands" }));
    expect(copy).toHaveBeenCalledWith(
      "Schedule commands",
      "myrlet update schedule:sched-1 --schedule-enabled false\nmyrlet delete schedule:sched-1",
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
    listDocumentRevisions: vi.fn().mockResolvedValue({ revisions: [prior] }) } as unknown as HubClient;
  const view = render(<DocumentsModal clientRef={{ current: client }} spaceId="x" workers={[]} canManage onClose={vi.fn()} onCopyText={vi.fn()} />);
  fireEvent.click(await view.findByText("Revisions"));
  const diff = await view.findByLabelText("Changes from prior revision to current");
  expect(diff.textContent).toContain("− old\n+ new");
  fireEvent.click(view.getByText("Restore as draft"));
  expect(putDocument).not.toHaveBeenCalled();
  fireEvent.click(view.getByText("Save rev 4"));
  await view.findByText("rev 4");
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
