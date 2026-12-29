import { render } from "@testing-library/react";
import { expect, it } from "vitest";
import { TokenBar } from "./TokenUsage";

it("pairs cache writes with the same visible ink in the bar and legend without inventing missing usage", () => {
  const { container, getByText, queryByText } = render(<TokenBar usage={{
    inputTokens: 100, cacheReadTokens: null, cacheWriteTokens: 25, outputTokens: 0, reasoningTokens: null,
  }} />);
  const segments = container.querySelectorAll<HTMLElement>(".usage-bar > span");
  expect(segments).toHaveLength(2);
  expect(segments[1].style.flexGrow).toBe("25");
  expect(segments[1].style.background).toBe("var(--text-muted)");
  expect(getByText("Cache write").previousElementSibling?.getAttribute("style")).toContain(segments[1].style.background);
  expect(queryByText("Cache read")).toBeNull();
});
