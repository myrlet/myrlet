import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { ExecutorKind } from "../../api/types";
import { harnessName, HarnessGlyph } from "./WorkerInventory";

afterEach(cleanup);

describe("HarnessGlyph", () => {
  it.each([
    ["claude", "IMG"],
    ["codex", "IMG"],
    ["pi", "SPAN"],
    ["acp", "svg"],
    ["process", "svg"],
  ] as const)("renders one consistent mark for %s", (kind: ExecutorKind, tag) => {
    const view = render(<HarnessGlyph kind={kind} />);
    const glyph = view.container.querySelector(`[data-kind="${kind}"]`);
    expect(glyph).toBeTruthy();
    expect(glyph?.tagName.toLowerCase()).toBe(tag.toLowerCase());
  });

  it("labels the local process distinctly", () => {
    expect(harnessName("process")).toBe("Local process");
    expect(harnessName("acp")).toBe("ACP");
  });
});
