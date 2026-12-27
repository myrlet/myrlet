// @vitest-environment node

import { describe, expect, it } from "vitest";

import { makeDeliverable, makeTaskRecord } from "../test/fixtures";
import { isRelated, taskDeliverables } from "./taskDeliverables";

function result(markdown: string) {
  return makeDeliverable({
    result: { markdown, sha256: "a".repeat(64), recordedAtMs: 1 },
  });
}

describe("task deliverables", () => {
  it("reads explicit Deliverable Links as outputs and Task references as related, deduplicating", () => {
    const task = makeTaskRecord("deliverables", {
      status: "finished",
      task: {
        ...makeTaskRecord("template").task,
        externalReferences: [
          "https://github.com/acme/repo/issues/7",
          "https://github.com/acme/repo/pull/42",
          "javascript:alert(1)",
        ],
      },
      deliverable: makeDeliverable({
        links: [
          { id: "lnk_1", title: "PR #42", url: "https://github.com/acme/repo/pull/42" },
        ],
        result: {
          markdown: "Opened [PR #99](https://github.com/acme/repo/pull/99).",
          sha256: "a".repeat(64),
          recordedAtMs: 1,
        },
      }),
    });
    const items = taskDeliverables(task);

    expect(items).toHaveLength(2);
    expect(items.map((item) => item.kind)).toEqual(["pullRequest", "issue"]);
    expect(items.map((item) => item.title)).toEqual(["PR #42", "Issue #7"]);
    expect(items.map((item) => item.source)).toEqual(["Deliverable Link", "Task reference"]);
    expect(items.map((item) => isRelated(item))).toEqual([false, true]);
  });

  it("never scrapes URLs out of Result Markdown prose", () => {
    const task = makeTaskRecord("no-scrape", {
      status: "finished",
      deliverable: result([
        "Opened [PR #9](https://github.com/acme/repo/pull/9).",
        "See https://example.com/guide and [Design](https://example.com/design.pdf).",
      ].join("\n")),
    });
    expect(taskDeliverables(task)).toEqual([]);
  });

  it("treats every explicit Deliverable Link as an output, even generic URLs or issues", () => {
    const task = makeTaskRecord("explicit-link", {
      status: "finished",
      deliverable: makeDeliverable({
        links: [
          {
            id: "lnk_1",
            title: "Hosted report",
            url: "https://example.com/report",
          },
          {
            id: "lnk_2",
            title: "PR",
            url: "https://github.com/acme/repo/pull/9",
          },
        ],
      }),
    });
    const items = taskDeliverables(task);
    expect(items).toEqual([
      {
        kind: "link",
        href: "https://example.com/report",
        title: "Hosted report",
        source: "Deliverable Link",
      },
      {
        kind: "pullRequest",
        href: "https://github.com/acme/repo/pull/9",
        title: "PR #9",
        source: "Deliverable Link",
      },
    ]);
    expect(items.every((item) => !isRelated(item))).toBe(true);
  });

  it("classifies self-hosted repository links as pull requests, issues, and commits", () => {
    const task = makeTaskRecord("self-hosted", {
      status: "finished",
      task: {
        ...makeTaskRecord("template").task,
        externalReferences: [
          "https://git.example.com/acme/repo/pull/42",
          "https://git.example.com/acme/repo/issues/7",
          "https://git.example.com/acme/repo/commit/abcdef1234567890",
        ],
      },
    });
    expect(taskDeliverables(task).map((item) => [item.kind, item.title])).toEqual([
      ["pullRequest", "PR #42"],
      ["issue", "Issue #7"],
      ["commit", "abcdef123456"],
    ]);
  });

  it("accepts a stored JSON reference object as a related resource", () => {
    const task = makeTaskRecord("json-reference", {
      task: {
        ...makeTaskRecord("template").task,
        externalReferences: [
          JSON.stringify({ type: "pull_request", url: "https://github.com/acme/repo/pull/11", title: "Release follow-up" }),
          JSON.stringify({ title: "No URL" }),
        ],
      },
    });
    const items = taskDeliverables(task);
    expect(items).toEqual([
      {
        kind: "pullRequest",
        href: "https://github.com/acme/repo/pull/11",
        title: "Release follow-up",
        source: "Task reference",
      },
    ]);
    expect(isRelated(items[0])).toBe(true);
  });
});
