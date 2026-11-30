/**
 * Theme-token contract for the docked and overlay Worker panel. jsdom does not
 * apply the bundled cascade faithfully, so this guards the relevant source
 * boundary without snapshotting the whole stylesheet.
 */

import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";

const tokensCss = readFileSync("src/styles/tokens.css", "utf8");

function selectorBeforeBrace(prefix: string): string {
  const start = tokensCss.indexOf(prefix);
  expect(start).toBeGreaterThanOrEqual(0);
  const open = tokensCss.indexOf("{", start);
  expect(open).toBeGreaterThan(start);
  return tokensCss.slice(start, open).trim();
}

describe("Worker panel theme tokens", () => {
  it("inherits the root data-theme rather than overriding docked panel colors", () => {
    expect(selectorBeforeBrace(':root[data-theme="light"]')).toBe(
      ':root[data-theme="light"]',
    );
    expect(selectorBeforeBrace(':root[data-theme="dark"]')).toBe(
      ':root[data-theme="dark"]',
    );
    expect(tokensCss).not.toContain(".workers-drawer-panel");
  });
});
