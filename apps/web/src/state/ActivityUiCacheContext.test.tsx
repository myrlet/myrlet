/**
 * Activity UI state is Workspace-scoped: it survives subtree remounts inside
 * one provider and is released when that Workspace (provider) unmounts.
 */

import { cleanup, render, screen } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it } from "vitest";

import {
  ActivityUiCacheProvider,
  useActivityUiCache,
} from "./ActivityUiCacheContext";

afterEach(cleanup);

function Writer() {
  const cache = useActivityUiCache();
  useEffect(() => {
    cache.write("task-1", { filter: "errors", query: "needle", expanded: new Set([3]) });
  }, [cache]);
  return null;
}

function Reader() {
  const cache = useActivityUiCache();
  const [value, setValue] = useState("none");
  useEffect(() => {
    const state = cache.read("task-1");
    setValue(
      state === undefined
        ? "none"
        : `${state.filter}:${state.query}:${[...state.expanded].join(",")}`,
    );
  }, [cache]);
  return <span data-testid="reader">{value}</span>;
}

describe("ActivityUiCache lifecycle", () => {
  it("keeps state while the same Workspace remains mounted", () => {
    const view = render(
      <ActivityUiCacheProvider>
        <Writer />
        <Reader />
      </ActivityUiCacheProvider>,
    );
    expect(screen.getByTestId("reader").textContent).toBe("errors:needle:3");

    // An Inspector subtree remount (the writer disappears) does not clear it.
    view.rerender(
      <ActivityUiCacheProvider>
        <Reader />
      </ActivityUiCacheProvider>,
    );
    expect(screen.getByTestId("reader").textContent).toBe("errors:needle:3");
  });

  it("releases state when the Workspace unmounts", () => {
    const first = render(
      <ActivityUiCacheProvider>
        <Writer />
        <Reader />
      </ActivityUiCacheProvider>,
    );
    expect(screen.getByTestId("reader").textContent).toBe("errors:needle:3");

    first.unmount();

    render(
      <ActivityUiCacheProvider>
        <Reader />
      </ActivityUiCacheProvider>,
    );
    expect(screen.getByTestId("reader").textContent).toBe("none");
  });
});
