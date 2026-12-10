/** The status bar makes a bounded Snapshot explicit instead of implying completeness. */

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { WorkspaceStatusBar } from "./WorkspaceStatusBar";

afterEach(cleanup);

describe("WorkspaceStatusBar completeness", () => {
  it("states loaded out of total when the Snapshot is bounded", () => {
    const { container } = render(
      <WorkspaceStatusBar
        connection="connected"
        workers={[]}
        boardMode
        atlasMeta={{ zoomPercent: 100, canRestore: false, onCanvas: 20, context: 0 }}
        matchedCount={20}
        loadedCount={500}
        totalTasks={1200}
        tasksTruncated
      />,
    );
    expect(container.textContent).toContain("500 / 1200 loaded");
  });

  it("omits redundant loaded count when the Snapshot is complete and unfiltered", () => {
    const { container } = render(
      <WorkspaceStatusBar
        connection="connected"
        workers={[]}
        boardMode={false}
        atlasMeta={{ zoomPercent: 100, canRestore: false, onCanvas: 0, context: 0 }}
        matchedCount={12}
        loadedCount={12}
        totalTasks={12}
        tasksTruncated={false}
      />,
    );
    expect(container.textContent).toContain("12 matching");
    expect(container.textContent).not.toContain("12 loaded");
    expect(container.textContent).not.toContain("snapshot limit");
  });

  it("stays quiet when loadedCount covers matchedCount and shows loaded only on partial load", () => {
    const { container } = render(
      <WorkspaceStatusBar
        connection="connected"
        workers={[]}
        boardMode={false}
        atlasMeta={{ zoomPercent: 100, canRestore: false, onCanvas: 0, context: 0 }}
        matchedCount={5}
        loadedCount={12}
        totalTasks={12}
        tasksTruncated={false}
      />,
    );
    expect(container.textContent).toContain("5 matching");
    expect(container.textContent).not.toContain("12 loaded");

    const partial = render(
      <WorkspaceStatusBar
        connection="connected"
        workers={[]}
        boardMode={false}
        atlasMeta={{ zoomPercent: 100, canRestore: false, onCanvas: 0, context: 0 }}
        matchedCount={12}
        loadedCount={5}
        totalTasks={12}
        tasksTruncated={false}
      />,
    );
    expect(partial.container.textContent).toContain("12 matching · 5 loaded");
  });

  it("qualifies Worker online count as last known while disconnected (UX-019)", () => {
    const { container } = render(
      <WorkspaceStatusBar
        connection="reconnecting"
        workers={[]}
        boardMode
        atlasMeta={{ zoomPercent: 100, canRestore: false, onCanvas: 0, context: 0 }}
        matchedCount={0}
        loadedCount={0}
      />,
    );
    expect(container.textContent).toContain("Workers 0/0 online (last known)");
  });
});
