// @vitest-environment node

import { expect, it } from "vitest";
import { tokenizeJson } from "./jsonTokens";

it("recognizes escaped keys and keeps literal-looking strings separate from numbers and literals", () => {
  const text = String.raw`{"a\"b" :["null",-1.2e+03,false,null]}`;
  const tokens = tokenizeJson(text);
  expect(tokens.map(token => token.text).join("")).toBe(text);
  expect(tokens.filter(token => token.kind !== "punct")).toEqual([
    { kind: "key", text: String.raw`"a\"b"` },
    { kind: "string", text: '"null"' },
    { kind: "number", text: "-1.2e+03" },
    { kind: "literal", text: "false" },
    { kind: "literal", text: "null" },
  ]);
});

it("keeps unknown spans verbatim and does not leak the tokenizer cursor across calls", () => {
  const quoted = JSON.stringify('🧭 "field" \\'.repeat(2_000));
  expect(tokenizeJson(`prefix ${quoted} untrue`)).toEqual([
    { kind: "plain", text: "prefix " },
    { kind: "string", text: quoted },
    { kind: "plain", text: " untrue" },
  ]);
  expect(tokenizeJson("")).toEqual([]);
  expect(tokenizeJson("true")).toEqual([{ kind: "literal", text: "true" }]);
});
