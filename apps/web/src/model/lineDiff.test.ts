// @vitest-environment node

import { expect, it } from "vitest";
import { lineDiff } from "./lineDiff";

it("distinguishes an empty document from a final empty line", () => {
  expect(lineDiff("", "")).toEqual([]);
  expect(lineDiff("", "one")).toEqual([{ kind: "added", text: "one" }]);
  expect(lineDiff("one\n", "one")).toEqual([
    { kind: "same", text: "one" }, { kind: "removed", text: "" },
  ]);
});

it("preserves both documents and the common suffix when a large replacement exceeds the LCS budget", () => {
  const before = `head\n${"old\n".repeat(1500)}tail\n`;
  const after = `head\n${"new\n".repeat(1500)}tail\n`;
  const diff = lineDiff(before, after);
  expect(diff.filter(line => line.kind === "same").map(line => line.text)).toEqual(["head", "tail", ""]);
  expect(diff.filter(line => line.kind !== "added").map(line => line.text).join("\n")).toBe(before);
  expect(diff.filter(line => line.kind !== "removed").map(line => line.text).join("\n")).toBe(after);
});
