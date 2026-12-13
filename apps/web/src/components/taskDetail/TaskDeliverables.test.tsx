/** Keep the latest Result and the Harness summary distinct. */
import { cleanup, render, screen, fireEvent } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { makeDeliverable, makeTaskRecord } from "../../test/fixtures";
import { ResultAndArtifacts } from "./ResultAndArtifacts";

afterEach(cleanup);

function renderDeliverables(task: ReturnType<typeof makeTaskRecord>) {
  const copy = vi.fn();
  render(<ResultAndArtifacts task={task} onCopyText={copy} />);
  return copy;
}

function withResult(markdown: string) {
  return makeDeliverable({
    result: { markdown, sha256: "a".repeat(64), recordedAtMs: 1 },
  });
}

describe("ResultAndArtifacts Result presence", () => {
  it("renders Markdown and copies the original source", async () => {
    const copy = renderDeliverables(makeTaskRecord("result-only", { deliverable: withResult("# Result") }));
    expect(await screen.findByRole("heading", { level: 1, name: "Result" })).toBeTruthy();
    fireEvent.click(screen.getByText("Copy"));
    expect(copy).toHaveBeenCalledWith("Result", "# Result");
    expect(screen.queryByText("None yet")).toBeNull();
  });

  it("shows a Summary-only Task without treating it as a Result", async () => {
    renderDeliverables(
      makeTaskRecord("summary-only", {
        deliverable: makeDeliverable({ summary: "Interim assistant message" }),
      }),
    );
    expect(screen.queryByRole("button", { name: "View result" })).toBeNull();
    expect(await screen.findByText("Interim assistant message")).toBeTruthy();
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
    expect(screen.getByText("Harness summary").closest("details")?.open).toBe(false);
    expect(screen.getByText("Harness summary")).toBeTruthy();
  });

  it("states the empty case when no part is present", () => {
    renderDeliverables(makeTaskRecord("neither"));
    expect(screen.queryByRole("button", { name: "View result" })).toBeNull();
    expect(screen.getByText("No result or artifacts yet.")).toBeTruthy();
  });
});

it("keeps attachments download-only, without reading their bytes on render", () => {
  const client = { getTaskArtifact: vi.fn() } as unknown as import("../../api/client").HubClient;
  const artifacts = ["first.png", "second.png", "data.json", "paper.pdf"].map((name, i) => ({
    name,
    id: String(i),
    sizeBytes: 5,
    sha256: "a",
    mediaType: i < 2 ? "image/png" : i === 2 ? "application/json" : "application/pdf",
  }));
  const task = makeTaskRecord("gallery", { deliverable: makeDeliverable({ artifacts }) });
  const view = render(<ResultAndArtifacts task={task} clientRef={{ current: client }} />);
  expect(screen.getAllByRole("button", { name: /Download/ })).toHaveLength(4);
  expect(view.container.querySelector("img,iframe,object")).toBeNull();
  expect(client.getTaskArtifact).not.toHaveBeenCalled();
});

it("keeps rendered GitHub links distinct from code samples and renders the collapsed summary as Markdown", async () => {
  const url = "https://github.com/example/demo/issues/29";
  renderDeliverables(
    makeTaskRecord("links", {
      deliverable: {
        ...withResult(`[Issue](${url}) ${url} \`https://github.com/example/demo/pull/31\` \`{ status }\``),
        summary: "## Delivered\n\n**Reviewed**",
      },
    }),
  );
  const strip = await screen.findByRole("list", { name: "Deliverable links" });
  expect(strip.querySelectorAll("a")).toHaveLength(1);
  expect(strip.querySelector("a")?.href).toBe(url);
  expect(screen.getByText("{ status }").hasAttribute("data-short")).toBe(true);
  fireEvent.click(screen.getByText("Harness summary"));
  expect(await screen.findByRole("heading", { name: "Delivered" })).toBeTruthy();
  expect(screen.getByText("Reviewed").tagName).toBe("STRONG");
});
