// @vitest-environment node

import { expect, it } from "vitest";
import { chatHeader } from "./chatHeader";

it("recognizes a ready-for-review prefix, not a quoted tag", () => {
  expect(chatHeader("@review [ready-for-review] #12 note")).toMatchObject({ label: "Ready for Review", pr: "12" });
  expect(chatHeader("see [ready-for-review]").status).toBeUndefined();
});

it("lifts only a leading review envelope, retaining recipients, review links and prose", () => {
  const sha = "abcde123".repeat(5);
  const href = "https://github.com/example/app/pull/433";
  const review = `review ${href}#pullrequestreview-12 (round 2) — [blocked]`;
  expect(chatHeader(`@review-a [changes-requested] ${href} head ${sha} ${review}`)).toEqual({
    status: "changes-requested", label: "Changes Requested", pr: "433", href, sha, body: `@review-a ${review}`,
  });
  expect(chatHeader(`[approved] PR #27 head \`${sha}\``)).toMatchObject({ pr: "27", sha, body: "" });
  expect(chatHeader("[blocked] waiting for a slot")).toMatchObject({ label: "Blocked", body: "waiting for a slot" });
});

it("does not elevate authored links, partial hashes, quoted statuses or arbitrary URLs", () => {
  for (const body of ["[approved](https://example.com)", "[correction] PR #12", "    [merged]", "See [blocked]", "> [approved]"]) {
    expect(chatHeader(body)).toEqual({ body });
  }
  const url = "https://github.com/a/b/pull/1#discussion_r2";
  expect(chatHeader(`[merged] ${url}`)).toMatchObject({ body: url });
  expect(chatHeader("[review-requested] head 123abcd")).toMatchObject({ body: "head 123abcd" });
});
