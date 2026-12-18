import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createRef } from "react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { DocumentRecord, RoleRecord, SpaceMessage } from "../api/types";
import { makeSnapshot, makeWorker } from "../test/fixtures";
import { selectTaskPresentation } from "../model/taskPresentation";
import { TaskCard } from "./TaskCard";
import { TaskCardFactsProvider } from "../state/TaskCardFacts";
import { buildTaskRelationIndex } from "../model/taskRelations";
import { RolesModal } from "./roles/RolesModal";
import { DocumentsModal } from "./documents/DocumentsModal";
import { SpaceChatWorkbench } from "./chat/SpaceChatWorkbench";
import { FlowView } from "./views/FlowView";
import { AttentionBoardView } from "./views/AttentionBoardView";

afterEach(cleanup);

const SPACES = [
  { id: "general", name: "General", taskCount: 1 },
  { id: "myrlet", name: "Myrlet", taskCount: 2 },
];

describe("Hub collaboration UI (#402 Documents, #403 Roles & Handles, #404 Space Chat)", () => {
  it("shows readable @handle on TaskCard when present", () => {
    const task = makeSnapshot("t-handle", { title: "Review PR", status: "running", handle: "ui-review" });
    const view = render(<TaskCard presentation={selectTaskPresentation(task)} />);
    expect(view.container.querySelector(".triage-handle")?.textContent).toBe("@ui-review");
  });

  it("lists and creates Role blueprints in RolesModal", async () => {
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
    const putRole = vi.fn().mockResolvedValue({ ...role, name: "docs-writer", description: "Docs role" });
    const client = {
      listRoles: vi.fn().mockResolvedValue({ roles: [role] }),
      listPrompts: vi.fn().mockResolvedValue({ prompts: [] }),
      putRole,
      deleteRole: vi.fn(),
    } as unknown as HubClient;
    const clientRef = { current: client };

    const view = render(
      <RolesModal
        clientRef={clientRef}
        spaces={SPACES}
        workers={[makeWorker("w1", { name: "Mac mini" })]}
        capabilities={[{ name: "node", description: "Node 22", createdAtMs: 1_700_000_000_000 }]}
        canManage
        onClose={vi.fn()}
        onCopyText={vi.fn()}
      />,
    );

    await waitFor(() => expect(view.getByText("Frontend code review blueprint")).toBeTruthy());
    expect(view.getByText("role:web-reviewer")).toBeTruthy();

    fireEvent.click(view.getByText("New Role"));
    fireEvent.change(view.getByPlaceholderText("e.g. frontend-reviewer"), { target: { value: "docs-writer" } });
    fireEvent.change(view.getByPlaceholderText("What this Role is designed to run"), { target: { value: "Docs role" } });
    fireEvent.click(view.getByText("Save Role"));

    await waitFor(() => expect(putRole).toHaveBeenCalledWith("docs-writer", expect.objectContaining({ description: "Docs role" })));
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
        spaces={SPACES}
        currentSpace="myrlet"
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
      markdown: "Ready for review @owner",
      createdAtMs: 1_700_000_000_000,
      mentions: ["@owner"],
      deliveries: [{ target: "@owner", outcome: "inbox" }],
      inInbox: true,
      visibility: "space",
    };
    const posted: SpaceMessage = {
      id: "msg-2",
      spaceId: "myrlet",
      senderKind: "admin",
      markdown: "@ui-review please check dark mode",
      createdAtMs: 1_700_000_005_000,
      mentions: ["@ui-review"],
      deliveries: [{ target: "@ui-review", outcome: "appended", requestId: "chat_msg-2_task-a" }],
      inInbox: false,
      visibility: "space",
    };
    const postSpaceMessage = vi.fn().mockResolvedValue(posted);
    const client = {
      listSpaceMessages: vi.fn().mockResolvedValue({ messages: [msg], nextCursor: null }),
      postSpaceMessage,
    } as unknown as HubClient;

    const view = render(
      <SpaceChatWorkbench
        clientRef={{ current: client }}
        spaces={SPACES}
        currentSpace="myrlet"
        tasks={[makeSnapshot("task-a", { spaceId: "myrlet", status: "running", handle: "ui-review", title: "UI Review" })]}
        workers={[makeWorker("w1", { name: "Mac mini" })]}
        canPost
        fallbackRef={createRef<HTMLButtonElement>()}
        onOpenTask={vi.fn()}
        onOpenInbox={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    await waitFor(() => expect(view.getByText("Ready for review @owner")).toBeTruthy());
    expect(view.getByText("In Inbox")).toBeTruthy();

    const textarea = view.getByLabelText("Message myrlet");
    fireEvent.change(textarea, { target: { value: "Hello @all" } });
    expect(view.getByText(/@all is disabled/i)).toBeTruthy();

    fireEvent.change(textarea, { target: { value: "@ui-review please check dark mode" } });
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

  it("groups active dependency chains in FlowView and highlights dependencies in AttentionBoardView", () => {
    const upstream = makeSnapshot("t-up", { title: "Upstream run", status: "running" });
    const downstream = makeSnapshot("t-down", {
      title: "Downstream held",
      status: "held",
      dependencies: [{ taskId: "t-up", condition: "finished" }],
      blockedBy: [{ taskId: "t-up", status: "running", condition: "finished" }],
    });
    const standalone = makeSnapshot("t-solo", { title: "Solo idle", status: "idle" });
    const tasks = [upstream, downstream, standalone];

    const flow = render(
      <TaskCardFactsProvider tasks={tasks} graph={buildTaskRelationIndex(tasks)} workers={[]} selected={null} client={null}>
        <FlowView tasks={tasks} workers={[]} selectedTaskId={null} onSelectTask={vi.fn()} />
      </TaskCardFactsProvider>,
    );
    expect(flow.getByText("Active Pipelines")).toBeTruthy();
    expect(flow.getByText("Independent Active")).toBeTruthy();
    expect(flow.container.querySelectorAll(".flow-stage-col")).toHaveLength(2);
    flow.unmount();

    const board = render(
      <TaskCardFactsProvider tasks={tasks} graph={buildTaskRelationIndex(tasks)} workers={[]} selected={null} client={null}>
        <AttentionBoardView tasks={tasks} workers={[]} selectedTaskId={null} onSelectTask={vi.fn()} />
      </TaskCardFactsProvider>,
    );
    expect(board.getByText("Running Now")).toBeTruthy();
    expect(board.getByText("Blocked & Queued")).toBeTruthy();
    const downCard = board.container.querySelector('[data-task-id="t-down"]')!;
    fireEvent.mouseEnter(downCard);
    expect(board.container.querySelector('[data-task-id="t-up"]')?.getAttribute("data-relation")).toBe("upstream");
  });
});
