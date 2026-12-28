/** A render exception is contained with a usable fallback, not a blank page. */

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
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
  it("recovers by clearing only the two view preferences", () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    localStorage.setItem("myrlet.atlas.positions", "broken");
    localStorage.setItem("myrlet.theme", "dark");
    localStorage.setItem("unrelated", "keep");
    function View() {
      if (localStorage.getItem("myrlet.atlas.positions")) throw new Error("invalid saved view");
      return <main>Workspace restored</main>;
    }
    try {
      render(<ErrorBoundary><View /></ErrorBoundary>);
      fireEvent.click(screen.getByRole("button", { name: "Reset view" }));
      expect(screen.getByRole("main").textContent).toBe("Workspace restored");
      expect(localStorage.getItem("myrlet.theme")).toBeNull();
      expect(localStorage.getItem("unrelated")).toBe("keep");
    } finally {
      localStorage.removeItem("myrlet.atlas.positions");
      localStorage.removeItem("myrlet.theme");
      localStorage.removeItem("unrelated");
    }
  });
});
