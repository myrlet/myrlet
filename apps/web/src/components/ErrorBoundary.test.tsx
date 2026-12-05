/** A render exception is contained with a usable fallback, not a blank page. */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ErrorBoundary } from "./ErrorBoundary";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function Explodes(): never {
  throw new Error("boom during render");
}

describe("ErrorBoundary", () => {
  it("renders the fallback and a recovery action when a child throws", () => {
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => undefined);

    render(
      <ErrorBoundary surface="workspace">
        <Explodes />
      </ErrorBoundary>,
    );

    expect(screen.getByRole("alert")).toBeTruthy();
    expect(screen.getByText("Something went wrong in the interface")).toBeTruthy();
    expect(screen.getByText("boom during render")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Reload" })).toBeTruthy();
    expect(consoleError).toHaveBeenCalled();
  });
});
