/** Task Result presentation: the active Markdown deliverable only, with no separate Summary. */
import { cleanup, render, screen, fireEvent, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { HubApiError } from "../../api/http";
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

describe("ResultAndArtifacts Task Result presence", () => {
  it("renders Markdown under the Task Result heading and copies the original source", async () => {
    const copy = renderDeliverables(makeTaskRecord("result-only", { deliverable: withResult("# Result") }));
    expect(await screen.findByRole("heading", { level: 1, name: "Result" })).toBeTruthy();
    expect(screen.getByRole("region", { name: "Task Result" })).toBeTruthy();
    fireEvent.click(screen.getByText("Copy"));
    expect(copy).toHaveBeenCalledWith("Task Result", "# Result");
    expect(screen.queryByText("None yet")).toBeNull();
  });

  it("copies one fenced block without prose, soft wraps or the renderer's trailing newline", async () => {
    const code = "if ready:\n    print('" + "long".repeat(40) + "')\n\n    send()";
    const markdown = `Check this first.\n\n\`\`\`python\n${code}\n\`\`\`\n\nNext step.`;
    const copy = renderDeliverables(makeTaskRecord("code", { deliverable: withResult(markdown) }));
    fireEvent.click(await screen.findByRole("button", { name: "Copy code" }));
    expect(copy).toHaveBeenCalledWith("code", code);
    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    expect(copy).toHaveBeenLastCalledWith("Task Result", markdown);
  });

  it("reuses rendered column names for narrow reports without flattening cell content", async () => {
    const markdown = "| Host | **Build** | Size | State | Notes |\n|---|---|---|---|---|\n| Mac | `arm64` | 20MB | Ready | [Log](https://example.org) |";
    renderDeliverables(makeTaskRecord("wide", { deliverable: withResult(markdown) }));
    const table = await screen.findByRole("table");
    expect(within(table).getAllByRole("columnheader")).toHaveLength(5);
    expect(within(table).getAllByRole("cell").map(cell => cell.dataset.column))
      .toEqual(["Host", "Build", "Size", "State", "Notes"]);
    expect(within(table).getByRole("link", { name: "Log" }).getAttribute("href")).toBe("https://example.org");
  });

  it("navigates rendered sections without treating quotations or code samples as chapters", async () => {
    const markdown = ["# Report", "## Work", "> ## Quote", "### Detail", "```", "## Example", "```", "## Checks"].join("\n\n");
    const view = render(<ResultAndArtifacts task={makeTaskRecord("sections", { deliverable: withResult(markdown) })} />);
    const outline = await screen.findByRole("button", { name: "Result outline" });
    expect(screen.queryByRole("menu")).toBeNull();
    fireEvent.click(outline);
    const menu = await screen.findByRole("menu", { name: "Result outline" });
    expect(within(menu).getAllByRole("menuitem").map(item => item.textContent))
      .toEqual(["Top of deliverables", "Work", "Checks"]);
    const checks = screen.getByRole("heading", { name: "Checks" });
    checks.scrollIntoView = vi.fn();
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Checks" }));
    await waitFor(() => expect(document.activeElement).toBe(checks));
    expect(checks.scrollIntoView).toHaveBeenCalledWith({ block: "start" });
    const top = view.container.querySelector<HTMLElement>(".bench-outputs")!;
    top.scrollIntoView = vi.fn();
    fireEvent.click(outline);
    fireEvent.click(await screen.findByRole("menuitem", { name: "Top of deliverables" }));
    await waitFor(() => expect(document.activeElement).toBe(top));
    view.rerender(<ResultAndArtifacts task={makeTaskRecord("sections", { deliverable: withResult("# Short") })} />);
    await waitFor(() => expect(screen.queryByRole("button", { name: "Result outline" })).toBeNull());
  });

  it("states the empty case for a Task with no Result, links or artifacts", () => {
    renderDeliverables(makeTaskRecord("neither"));
    expect(screen.queryByRole("button", { name: "View result" })).toBeNull();
    expect(screen.getByText("No deliverables yet.")).toBeTruthy();
  });

  it("shows an Artifact-only Task without inventing a Result", () => {
    const artifacts = [
      { id: "1", name: "report.md", sha256: "b", mediaType: "text/markdown", sizeBytes: 5 },
    ];
    renderDeliverables(makeTaskRecord("artifacts-only", { deliverable: makeDeliverable({ artifacts }) }));
    expect(screen.queryByRole("region", { name: "Task Result" })).toBeNull();
    expect(screen.getByRole("list", { name: "Artifacts" })).toBeTruthy();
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

it("keeps unregistered GitHub links inside the original report", async () => {
  const url = "https://github.com/example/demo/issues/29";
  renderDeliverables(
    makeTaskRecord("links", {
      deliverable: withResult(`[Issue](${url}) ${url} \`https://github.com/example/demo/pull/31\` \`{ status }\``),
    }),
  );
  expect((await screen.findByRole("link", { name: /Issue/ })).getAttribute("href")).toBe(url);
  expect(screen.queryByRole("list", { name: "Deliverable links" })).toBeNull();
  expect(screen.getByText("{ status }").hasAttribute("data-short")).toBe(true);
});

it("previews the matching Hub result without requesting any artifact bytes", async () => {
  const getTaskArtifact = vi.fn();
  const client = { getTaskArtifact } as unknown as import("../../api/client").HubClient;
  const task = makeTaskRecord("matching", {
    deliverable: {
      ...withResult("# Published"),
      artifacts: [
        { id: "1", name: "result.md", sha256: "a".repeat(64), mediaType: "text/markdown", sizeBytes: 11 },
        { id: "2", name: "different.md", sha256: "b".repeat(64), mediaType: "text/markdown", sizeBytes: 11 },
      ],
    },
  });
  render(<ResultAndArtifacts task={task} clientRef={{ current: client }} />);
  expect(screen.getByRole("button", { name: "Download different.md" })).toBeTruthy();
  const body = screen.getByRole("region", { name: "Task Result" }).querySelector<HTMLElement>(".task-result-body")!;
  body.scrollIntoView = vi.fn();
  fireEvent.click(screen.getByRole("button", { name: "View result for result.md" }));
  expect(body.scrollIntoView).toHaveBeenCalledWith({ block: "start" });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement?.contains(await screen.findByRole("heading", { name: "Published" }))).toBe(true);
  expect(screen.getByRole("button", { name: "Download result.md" })).toBeTruthy();
  expect(getTaskArtifact).not.toHaveBeenCalled();
});

describe("Artifact downloads the Hub cannot serve", () => {
  const artifact = {
    id: "art_missing",
    name: "release.tar.gz",
    sha256: "c".repeat(64),
    mediaType: "application/gzip",
    sizeBytes: 2048,
  };

  function renderWith(getTaskArtifact: ReturnType<typeof vi.fn>) {
    const client = { getTaskArtifact } as unknown as import("../../api/client").HubClient;
    const task = makeTaskRecord("unavailable", { deliverable: makeDeliverable({ artifacts: [artifact] }) });
    render(<ResultAndArtifacts task={task} clientRef={{ current: client }} />);
  }

  it("keeps the metadata listed and marks the Artifact unavailable on 404", async () => {
    const getTaskArtifact = vi
      .fn()
      .mockRejectedValue(new HubApiError(404, "NotFound", "artifact content not found"));
    renderWith(getTaskArtifact);

    fireEvent.click(screen.getByRole("button", { name: "Download release.tar.gz" }));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "release.tar.gz is unavailable. The Hub keeps its metadata but cannot serve the file.",
    );
    const item = await screen.findByRole("button", { name: "Download release.tar.gz (unavailable)" });
    expect(item.textContent).toContain("2.0 KiB");
    expect(item.textContent).toContain("Unavailable");

    // Dismissing the notice does not remove the Artifact or its unavailable state; selecting retries.
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.getByRole("button", { name: "Download release.tar.gz (unavailable)" })).toBeTruthy();
    fireEvent.click(item);
    await waitFor(() => expect(getTaskArtifact).toHaveBeenCalledTimes(2));
  });

  it("never saves a body whose size differs from the confirmed metadata", async () => {
    const getTaskArtifact = vi.fn().mockResolvedValue(new Blob(["short"]));
    const createObjectURL = vi.fn(() => "blob:unused");
    const original = URL.createObjectURL;
    URL.createObjectURL = createObjectURL;
    try {
      renderWith(getTaskArtifact);
      fireEvent.click(screen.getByRole("button", { name: "Download release.tar.gz" }));
      expect(await screen.findByRole("button", { name: "Download release.tar.gz (unavailable)" })).toBeTruthy();
      expect(createObjectURL).not.toHaveBeenCalled();
    } finally {
      URL.createObjectURL = original;
    }
  });

  it("reports a transient failure without marking the Artifact unavailable", async () => {
    const getTaskArtifact = vi.fn().mockRejectedValue(new HubApiError(503, "Unavailable", "Hub is restarting"));
    renderWith(getTaskArtifact);

    fireEvent.click(screen.getByRole("button", { name: "Download release.tar.gz" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Hub is restarting");
    expect(screen.getByRole("button", { name: "Download release.tar.gz" })).toBeTruthy();
    expect(screen.queryByText("Unavailable")).toBeNull();
  });
});

it("shows each current Deliverable entry's own source Round", () => {
  const task = makeTaskRecord("deliverable-rounds", {
    deliverable: makeDeliverable({
      artifacts: [
        {
          id: "art_1",
          name: "report.md",
          mediaType: "text/markdown",
          sizeBytes: 5,
          sha256: "b".repeat(64),
          sourceRoundNumber: 1,
        },
      ],
      links: [
        {
          id: "lnk_1",
          title: "Pull request",
          url: "https://example.com/pr/1",
          sourceRoundNumber: 2,
        },
      ],
    }),
  });
  render(<ResultAndArtifacts task={task} onCopyText={vi.fn()} />);
  expect(screen.getByRole("button", { name: "Download report.md" }).getAttribute("aria-description")).toBe("Registered in Round 1");
  expect(screen.getByRole("link").getAttribute("aria-description")).toBe("Registered in Round 2");
  expect(screen.queryByText(/^Round \d+$/)).toBeNull();
});
