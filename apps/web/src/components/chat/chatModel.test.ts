// @vitest-environment node

import { describe, expect, it } from "vitest";
import type { SpaceMessage } from "../../api/types";
import { makeSnapshot, makeWorker } from "../../test/fixtures";
import {
  buildChatRows,
  filterChatRows,
  mentionCandidatesOf,
  mentionPreview,
  messageProse,
  recentChatRoutes,
  searchChatHits,
} from "./chatModel";

const message = (overrides: Partial<SpaceMessage>): SpaceMessage => ({
  id: "m1",
  spaceId: "team",
  senderKind: "task",
  markdown: "Hello",
  createdAtMs: 100,
  mentions: [],
  deliveries: [],
  inInbox: false,
  visibility: "space",
  ...overrides,
});

describe("Space Chat model helpers", () => {
  it("resolves sender labels and handoff routes from loaded records", () => {
    const task = makeSnapshot("t1", { handle: "builder", status: "running", spaceId: "team" });
    const target = makeSnapshot("t2", { handle: "reviewer", status: "running", spaceId: "team" });
    const worker = makeWorker("w1", { name: "Mac mini" });
    const rows = buildChatRows([
      message({ id: "m1", taskId: "t1", senderKind: "task", senderWorkerId: "w1",
        markdown: "[review-requested] PR #42 hello", deliveries: [{ target: "reviewer", outcome: "appended", requestId: "chat_m1_t2" }] }),
      message({ id: "m2", senderKind: "owner", senderWorkerId: "w1" }),
      message({ id: "m3", senderKind: "admin" }),
    ], new Map([["t1", task], ["t2", target]]), [task, target], new Map([["w1", worker]]));
    expect(rows.map(row => row.senderLabel)).toEqual(["@builder", "Owner · Mac mini", "Admin"]);
    expect(rows[0].header).toMatchObject({ label: "Review Requested", pr: "42" });
    const routes = [...recentChatRoutes(rows).values()];
    expect(routes).toEqual([{ from: "@builder", to: "@reviewer", id: "t2", pr: "42", status: "running" }]);
  });

  it("filters by handoff, selected Task and participant", () => {
    const task = makeSnapshot("t1", { handle: "builder" });
    const rows = buildChatRows([
      message({ id: "m1", taskId: "t1", markdown: "[approved] #1 done" }),
      message({ id: "m2", senderKind: "admin", markdown: "note" }),
    ], new Map([["t1", task]]), [task], new Map());
    expect(filterChatRows(rows, "Handoffs", null, null).map(r => r.msg.id)).toEqual(["m1"]);
    expect(filterChatRows(rows, "Selected task", "t1", null).map(r => r.msg.id)).toEqual(["m1"]);
    expect(filterChatRows(rows, "All", null, "Admin").map(r => r.msg.id)).toEqual(["m2"]);
  });

  it("matches PR numbers without matching longer numbers and searches text otherwise", () => {
    const rows = buildChatRows([
      message({ id: "a", markdown: "[merged] https://github.com/org/repo/pull/423\nPassed" }),
      message({ id: "b", markdown: "#4234 other" }),
    ], new Map(), [], new Map());
    expect(searchChatHits(rows, "#423").map(r => r.msg.id)).toEqual(["a"]);
    expect(searchChatHits(rows, "#4234").map(r => r.msg.id)).toEqual(["b"]);
    expect(searchChatHits(rows, "passed").map(r => r.msg.id)).toEqual(["a"]);
    expect(searchChatHits(rows, "")).toEqual([]);
  });

  it("derives mention tokens, candidates and draft guards", () => {
    const tasks = [
      makeSnapshot("a", { handle: "build", status: "running", spaceId: "team" }),
      makeSnapshot("b", { handle: "builder", status: "finished", spaceId: "team" }),
      makeSnapshot("c", { handle: "builder2", status: "running", spaceId: "other" }),
    ];
    expect(mentionPreview("Hi @bu").query).toBe("bu");
    expect(mentionPreview("plain").query).toBeNull();
    expect(mentionCandidatesOf(tasks.filter(t => t.spaceId === "team" && t.status !== "finished"), "bu", false).map(t => t.handle))
      .toEqual(["build"]);
    expect(mentionCandidatesOf(tasks, "bu", true)).toEqual([]);
    expect(mentionPreview("@all hi").guard).toContain("@all is disabled");
    expect(mentionPreview("@a @b @c @d @e @f").guard).toContain("at most 5");
    expect(mentionPreview("one @dev").guard).toBe("");
  });

  it("counts distinct prose roles and ignores code, destinations and escaped tokens", () => {
    const draft = "@role:dev.ops @role:qa_1 @role:dev.ops. `@all` ``@a ` @b``\n> - ~~~\n> @all\n> ~~~\n```ts\n@all\n```\n\\@a [link](/(@b)) https://x/@c";
    expect(mentionPreview(draft).guard).toBe("");
    expect(mentionPreview(draft).hint).toMatch(/^2\/5/);
    expect(mentionPreview(`${draft} @a @b @c @d`).guard).toContain("at most 5");
    expect(mentionPreview("```\n@dev").query).toBeNull();
    expect(mentionPreview("` unmatched @all").guard).toContain("disabled");
  });

  it("strips only the leading recipient mention", () => {
    const recipient = { target: "reviewer", outcome: "appended" as const, label: "@reviewer" };
    expect(messageProse("@reviewer hi there", recipient, makeSnapshot("t", {}))).toBe("hi there");
    expect(messageProse("@other hi", recipient, makeSnapshot("t", {}))).toBe("@other hi");
  });
});
