/**
 * Result vs Summary semantics on the Task surface.
 *
 * A Deliverable Summary is the Harness's last assistant text, explicitly not a
 * Result. The Result reader and its "View result" trigger must be driven only by
 * `deliverable.result`; a Summary never masquerades as one.
 */

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeDeliverable, makeTaskRecord } from "../../test/fixtures";
import { ResultAndArtifacts } from "./ResultAndArtifacts";

afterEach(cleanup);

function renderDeliverables(task: ReturnType<typeof makeTaskRecord>) {
  return render(
    <ResultAndArtifacts task={task} outputs={[]} showEmptyState onOpenReport={vi.fn()} />,
  );
}

function withResult(markdown: string) {
  return makeDeliverable({
    result: { markdown, sha256: "a".repeat(64), recordedAtMs: 1 },
  });
}

describe("ResultAndArtifacts Result presence", () => {
  it("offers the reader for a Result-only Task", () => {
    renderDeliverables(
      makeTaskRecord("result-only", { deliverable: withResult("# Result") }),
    );
    expect(screen.getByRole("button", { name: "View result" })).toBeTruthy();
    expect(screen.queryByText("None yet")).toBeNull();
  });

  it("shows a Summary-only Task without treating it as a Result", () => {
    renderDeliverables(
      makeTaskRecord("summary-only", {
        deliverable: makeDeliverable({ summary: "Interim assistant message" }),
      }),
    );
    expect(screen.queryByRole("button", { name: "View result" })).toBeNull();
    expect(screen.getByText("Interim assistant message")).toBeTruthy();
    expect(screen.queryByText("None yet")).toBeNull();
  });

  it("labels the native summary apart from the Hub result when both exist", () => {
    renderDeliverables(
      makeTaskRecord("both", {
        deliverable: makeDeliverable({
          summary: "Interim assistant message",
          result: { markdown: "# Result", sha256: "a".repeat(64), recordedAtMs: 1 },
        }),
      }),
    );
    expect(screen.getByRole("button", { name: "View result" })).toBeTruthy();
    expect(screen.getByText("Hub result")).toBeTruthy();
    expect(screen.getByText("Harness summary")).toBeTruthy();
  });

  it("states the empty case when no part is present", () => {
    renderDeliverables(makeTaskRecord("neither"));
    expect(screen.queryByRole("button", { name: "View result" })).toBeNull();
    expect(screen.getByText("None yet")).toBeTruthy();
  });
});
