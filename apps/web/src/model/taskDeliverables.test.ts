import { describe, expect, it } from "vitest";

import { makeDeliverable, makeTaskRecord } from "../test/fixtures";
import { isRelated, taskDeliverables } from "./taskDeliverables";

function result(markdown: string) {
  return makeDeliverable({
    result: { markdown, sha256: "a".repeat(64), recordedAtMs: 1 },
  });
}

describe("task deliverables", () => {
  it("uses explicit Task references and the Result's explicit PR link, deduplicating", () => {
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
      deliverable: result("Opened [PR #42](https://github.com/acme/repo/pull/42)."),
    });
    const items = taskDeliverables(task);

    expect(items).toHaveLength(2);
    expect(items.map((item) => item.kind)).toEqual(["pullRequest", "issue"]);
    expect(items.map((item) => item.title)).toEqual(["PR #42", "Issue #7"]);
    expect(items.map((item) => item.source)).toEqual(["Harness Result", "Task reference"]);
  });

  it("keeps a generic URL from the report as a related link", () => {
    const task = makeTaskRecord("no-deliverables", {
      status: "finished",
      deliverable: result("## Summary\n\nSee https://example.com/guide for context."),
    });
    const resources = taskDeliverables(task);
    expect(resources).toHaveLength(1);
    expect(isRelated(resources[0])).toBe(true);
  });

  it("collects multiple linked outputs in Markdown and leaves issues as references", () => {
    const task = makeTaskRecord("outputs", {
      deliverable: result([
        "[Patch](https://github.com/acme/repo/commit/1234567890ab)",
        "[Build](https://github.com/acme/repo/releases/download/v1/out.zip)",
        "[Design][doc] and [Tracker](https://github.com/acme/repo/issues/1)",
        "", "[doc]: https://example.com/design.pdf",
      ].join("\n")),
    });
    const resources = taskDeliverables(task);
    expect(resources.map(item => [item.kind, isRelated(item)])).toEqual([
      ["commit", false], ["file", false], ["document", false], ["issue", true],
    ]);
  });

  it("labels a Result-only PR as a Harness Result", () => {
    const task = makeTaskRecord("result-only", {
      status: "finished",
      deliverable: result("Opened [PR #9](https://github.com/acme/repo/pull/9)."),
    });
    expect(taskDeliverables(task)).toEqual([
      {
        kind: "pullRequest",
        href: "https://github.com/acme/repo/pull/9",
        title: "PR #9",
        source: "Harness Result",
      },
    ]);
  });

  it("treats an explicit Deliverable Link as an output, not a related reference", () => {
    const task = makeTaskRecord("explicit-link", {
      status: "finished",
      deliverable: makeDeliverable({
        links: [
          {
            id: "lnk_1",
            title: "Hosted report",
            url: "https://example.com/report",
          },
        ],
      }),
    });
    expect(taskDeliverables(task)).toEqual([
      {
        kind: "link",
        href: "https://example.com/report",
        title: "Hosted report",
        source: "Deliverable Link",
      },
    ]);
    expect(isRelated(taskDeliverables(task)[0])).toBe(false);
  });

  it("turns a generic link label into the explicit issue or PR number", () => {
    const task = makeTaskRecord("generic-label", {
      status: "finished",
      deliverable: result("Opened [PR](https://github.com/acme/repo/pull/9)."),
    });
    expect(taskDeliverables(task)[0]?.title).toBe("PR #9");
  });

  it("accepts a stored JSON reference object without inventing a resource", () => {
    const task = makeTaskRecord("json-reference", {
      task: {
        ...makeTaskRecord("template").task,
        externalReferences: [
          JSON.stringify({ type: "pull_request", url: "https://github.com/acme/repo/pull/11", title: "Release follow-up" }),
          JSON.stringify({ title: "No URL" }),
        ],
      },
    });
    expect(taskDeliverables(task)).toEqual([
      {
        kind: "pullRequest",
        href: "https://github.com/acme/repo/pull/11",
        title: "Release follow-up",
        source: "Task reference",
      },
    ]);
  });
});
