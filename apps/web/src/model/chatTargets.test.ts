// @vitest-environment node

import { expect, it } from "vitest";
import type { SpaceMessage } from "../api/types";
import { buildChatRows, filterChatRows, mentionPreview, recentChatRoutes, soleRecipient } from "../components/chat/chatModel";
import { makeSnapshot } from "../test/fixtures";
import { draftMentions } from "./chatTargets";

it("keeps mixed receipts per target and routes only the confirmed live handoff", () => {
  const tasks = [
    makeSnapshot("sender", { status: "running" }),
    makeSnapshot("other", { spaceId: "other", handle: "qa", status: "running" }),
    makeSnapshot("review", { handle: "qa", status: "idle" }),
    makeSnapshot("queued"),
    makeSnapshot("done", { status: "finished" }),
    makeSnapshot("busy", { handle: "build", status: "running" }),
  ];
  const post: SpaceMessage = {
    id: "m1", spaceId: "general", senderKind: "task", taskId: "sender", createdAtMs: 10,
    visibility: "space", inInbox: true, markdown: "@qa @task:queued @task:done @build @owner",
    mentions: ["qa", "task:queued", "task:done", "build", "owner"],
    deliveries: [
      { target: "qa", outcome: "appended", requestId: "chat_m1_review" },
      { target: "task:queued", outcome: "rejected" },
      { target: "task:done", outcome: "skipped_finished" },
      { target: "build", outcome: "rate_limited" },
      { target: "owner", outcome: "inbox" },
    ],
  };
  const byId = new Map(tasks.map(t => [t.id, t]));
  const rows = buildChatRows([post, {
    ...post, id: "m2", senderKind: "admin", taskId: null, inInbox: false,
    markdown: "@owner", mentions: ["owner"], deliveries: [{ target: "owner", outcome: "attention" }],
  }], byId, tasks, new Map());
  expect(rows[0].deliveries).toMatchObject(post.deliveries);
  expect(soleRecipient(rows[0].deliveries)).toBeUndefined();
  expect(soleRecipient(rows[1].deliveries)).toMatchObject({ outcome: "attention", label: "@owner" });
  expect(filterChatRows(rows, "Selected task", "queued", null)).toEqual([rows[0]]);
  expect(filterChatRows(rows, "Handoffs", null, null)).toEqual([rows[0]]);
  expect([...recentChatRoutes(rows).values()]).toMatchObject([{ id: "review", to: "@qa" }]);

  const replacement = makeSnapshot("new", { handle: "qa", status: "running", createdAtMs: 20 });
  const settled = makeSnapshot("review", { handle: "qa", status: "finished" });
  const historical = buildChatRows([post], byId, [replacement, settled], new Map());
  expect(historical[0].deliveries[0].task?.id).toBe("review");
  expect(recentChatRoutes(historical).size).toBe(0);
});

it("deduplicates punctuated mentions and ignores email, links, code and escapes at the five-target limit", () => {
  const draft = "请看 @qa，@qa: @role:ui.dev_1... @owner: @admin @task:0123456789ABCDEF\n" +
    "qa@example.org [docs](path/(@all)) <mailto:a@b.test> `@all` \\@all";
  expect(draftMentions(draft).names).toEqual(new Set([
    "@qa", "@role:ui.dev_1", "@owner", "@admin", "@task:0123456789ABCDEF",
  ]));
  expect(mentionPreview(draft).guard).toBe("");
  expect(mentionPreview(`${draft}\n@build`)).toMatchObject({
    query: "build", guard: expect.stringContaining("at most 5"),
  });
  expect(mentionPreview(`${draft}\n@build @all:`).guard).toContain("@all is disabled");
});
