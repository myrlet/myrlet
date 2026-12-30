/** Task Result presentation: the active Markdown deliverable only, with no separate Summary. */
import { act, cleanup, render, screen, fireEvent, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import { deferred, makeDeliverable, makeTaskRecord } from "../../test/fixtures";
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

it("offers previews only for supported attachments and never fetches before an action", () => {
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
  expect(screen.getAllByRole("button", { name: /Preview/ })).toHaveLength(3);
  expect(screen.queryByRole("button", { name: "Preview paper.pdf" })).toBeNull();
  expect(view.container.querySelector("img,iframe,object")).toBeNull();
  expect(client.getTaskArtifact).not.toHaveBeenCalled();
});

describe("artifact preview ownership", () => {
  function bytes(text: string) {
    return Object.assign(new Blob([text]), {
      arrayBuffer: async () => new TextEncoder().encode(text).buffer,
      text: async () => text,
    });
  }

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  function gallery(sha256 = "00".repeat(32), name = "a.png", sizeBytes = 1) {
    vi.stubGlobal("crypto", { subtle: { digest: vi.fn(async () => new ArrayBuffer(32)) } });
    const createObjectURL = vi.fn((_blob: Blob) => "blob:preview");
    const revokeObjectURL = vi.fn();
    vi.stubGlobal("URL", Object.assign(class extends URL {}, { createObjectURL, revokeObjectURL }));
    const getTaskArtifact = vi.fn<HubClient["getTaskArtifact"]>();
    const client: Pick<HubClient, "getTaskArtifact"> = { getTaskArtifact };
    const clientRef = { current: client as HubClient };
    const artifacts = [
      { id: "a", name, sizeBytes, mediaType: "application/octet-stream", sha256 },
      { id: "b", name: "b.png", sizeBytes: 1, mediaType: "image/png", sha256 },
    ];
    const element = (id: string, files = artifacts) => (
      <ResultAndArtifacts task={makeTaskRecord(id, { deliverable: makeDeliverable({ artifacts: files }) })} clientRef={clientRef} />
    );
    const view = render(element("first"));
    const preview = (id = "a") => fireEvent.click(screen.getByRole("button", { name: `Preview ${id === "a" ? name : "b.png"}` }));
    return { ...view, element, artifacts, preview, clientRef, getTaskArtifact, createObjectURL, revokeObjectURL };
  }

  it("opens a focused dialog and returns to the initiating file on Escape", async () => {
    const view = gallery();
    view.getTaskArtifact.mockResolvedValue(bytes("a"));
    const trigger = screen.getByRole("button", { name: "Preview a.png" });
    trigger.focus();
    view.preview("a");
    const image = await screen.findByRole("img", { name: "a.png" });
    const dialog = screen.getByRole("dialog", { name: "Preview a.png" });
    expect(dialog.contains(image)).toBe(true);
    const close = screen.getByRole("button", { name: "Close preview" });
    await waitFor(() => expect(document.activeElement).toBe(close));
    fireEvent.keyDown(close, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    expect(view.revokeObjectURL).toHaveBeenCalledExactlyOnceWith("blob:preview");
  });

  it("does not save a late download after replacement or leave another file busy", async () => {
    const view = gallery();
    const late = deferred<Blob>();
    view.getTaskArtifact.mockReturnValueOnce(late.promise);
    const download = screen.getByRole("button", { name: "Download a.png" });
    fireEvent.click(download);
    fireEvent.click(download);
    expect(view.getTaskArtifact).toHaveBeenCalledTimes(1);
    expect(download.getAttribute("aria-busy")).toBe("true");
    view.rerender(view.element("first", [{ ...view.artifacts[0], sha256: "a".repeat(64) }, view.artifacts[1]]));
    expect(view.getTaskArtifact.mock.calls[0][2]?.aborted).toBe(true);
    expect(screen.getByRole("button", { name: "Download b.png" }).hasAttribute("aria-disabled")).toBe(false);
    await act(async () => late.resolve(new Blob(["a"])));
    expect(view.createObjectURL).not.toHaveBeenCalled();
  });

  it("ignores superseded errors and late bytes without clearing the current preview", async () => {
    const view = gallery();
    const first = deferred<Blob>();
    const second = deferred<Blob>();
    view.getTaskArtifact.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise).mockResolvedValue(bytes("a"));
    view.preview();
    fireEvent.click(screen.getByRole("button", { name: "Close preview" }));
    view.preview("b");
    expect(view.getTaskArtifact.mock.calls[0][2]?.aborted).toBe(true);
    await act(async () => first.reject(new Error("stale preview")));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText("Loading preview…")).toBeTruthy();
    view.rerender(view.element("next"));
    expect(view.getTaskArtifact.mock.calls[1][2]?.aborted).toBe(true);
    view.preview();
    await screen.findByRole("img", { name: "a.png" });
    await act(async () => second.resolve(bytes("b")));
    expect(view.createObjectURL).toHaveBeenCalledTimes(1);
    expect(view.revokeObjectURL).not.toHaveBeenCalled();
    view.unmount();
    expect(view.revokeObjectURL).toHaveBeenCalledExactlyOnceWith("blob:preview");
  });

  it.each(["removed", "replaced", "session"])("discards a %s preview but keeps an unchanged file", async change => {
    const view = gallery();
    view.getTaskArtifact.mockResolvedValue(bytes("a"));
    view.preview();
    await screen.findByRole("img", { name: "a.png" });
    const [a, b] = view.artifacts;
    view.rerender(view.element("first", [{ ...a }, b]));
    expect(view.getTaskArtifact).toHaveBeenCalledTimes(1);
    expect(view.revokeObjectURL).not.toHaveBeenCalled();
    if (change === "session") view.clientRef.current = { getTaskArtifact: vi.fn() } as unknown as HubClient;
    view.rerender(view.element("first", change === "removed" ? [b] : change === "session" ? [a, b] : [{ ...a, sha256: "f".repeat(64) }, b]));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(view.revokeObjectURL).toHaveBeenCalledExactlyOnceWith("blob:preview");
  });

  it.each(["notes.md", "document.html", "data.csv", "trace.log", "data.json", "notes.txt", "review.png"])(
    "does not request oversized %s and still offers a download", async name => {
      const view = gallery(undefined, name, (name.endsWith(".png") ? 10 : 2) * 1024 * 1024 + 1);
      view.preview();
      expect((await screen.findByRole("alert")).textContent).toContain("too large");
      expect(view.getTaskArtifact).not.toHaveBeenCalled();
      expect(screen.getByRole("button", { name: "Download" })).toBeTruthy();
    },
  );

  it.each(["size", "digest", "unavailable"])("blocks unverified bytes on %s failure", async reason => {
    const view = gallery(reason === "digest" ? "f".repeat(64) : undefined);
    view.getTaskArtifact.mockResolvedValue(bytes(reason === "size" ? "two" : "a"));
    if (reason === "unavailable") vi.stubGlobal("crypto", {});
    view.preview();
    await screen.findByRole("alert");
    expect(view.createObjectURL).not.toHaveBeenCalled();
    expect(screen.queryByRole("img")).toBeNull();
  });

  it.each(["report.json", "report.txt", "report.log", "report.csv"])("keeps %s literal", async name => {
    const source = '<img src="/not-loaded">';
    const view = gallery(undefined, name, source.length);
    view.getTaskArtifact.mockResolvedValue(bytes(source));
    view.preview();
    expect((await screen.findByText(source)).tagName).toBe("CODE");
    expect(document.querySelector("img,iframe")).toBeNull();
  });

  it("reuses safe Markdown without raw HTML or remote images", async () => {
    const source = "# Notes\n\n![Sample](https://example.invalid/image.png)\n\n<script>bad()</script>";
    const view = gallery(undefined, "report.md", source.length);
    view.getTaskArtifact.mockResolvedValue(bytes(source));
    view.preview();
    await screen.findByRole("heading", { name: "Notes" });
    expect(screen.getByRole("dialog").querySelector("img,script,iframe")).toBeNull();
  });

  it("uses the verified SVG only as an image object URL", async () => {
    const source = "<svg><script>bad()</script></svg>";
    const view = gallery(undefined, "diagram.svg", source.length);
    view.getTaskArtifact.mockResolvedValue(bytes(source));
    view.preview();
    expect((await screen.findByRole("img")).getAttribute("src")).toBe("blob:preview");
    expect(view.createObjectURL.mock.calls[0][0]?.type).toBe("image/svg+xml");
    expect(document.querySelector(".artifact-image svg,object,iframe")).toBeNull();
  });

  it("isolates HTML in a scripts-only srcdoc with no network or parent privileges", async () => {
    const source = "<button>Local</button><script>void 0</script>";
    const view = gallery(undefined, "demo.html", source.length);
    view.getTaskArtifact.mockResolvedValue(bytes(source));
    view.preview();
    const frame = await screen.findByTitle("Sandboxed preview of demo.html") as HTMLIFrameElement;
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts");
    expect(frame.hasAttribute("src")).toBe(false);
    expect(frame.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(frame.srcdoc).toContain("connect-src 'none'");
    expect(frame.srcdoc).toContain("default-src 'none'");
    expect(frame.srcdoc.endsWith(source)).toBe(true);
    expect(screen.queryByText("Local")).toBeNull();
    expect(view.createObjectURL).not.toHaveBeenCalled();
  });

  it("does not promote an unrelated message into a preview dismissal", async () => {
    const view = gallery(undefined, "demo.html");
    view.getTaskArtifact.mockResolvedValue(bytes("a"));
    view.preview();
    const frame = await screen.findByTitle("Sandboxed preview of demo.html");
    frame.focus();
    fireEvent(window, new MessageEvent("message", { origin: "null", data: "artifact:escape", source: window }));
    expect(screen.getByRole("dialog")).toBeTruthy();
  });

  it("shows verified empty content distinctly from a missing file", async () => {
    const view = gallery(undefined, "empty.log", 0);
    view.getTaskArtifact.mockResolvedValueOnce(bytes(""))
      .mockRejectedValueOnce(new HubApiError(404, "NotFound", "missing"));
    view.preview();
    await screen.findByText("This file is empty.");
    fireEvent.click(screen.getByRole("button", { name: "Close preview" }));
    view.preview();
    expect((await screen.findByRole("alert")).textContent).toContain("empty.log is unavailable");
  });

  it("rechecks metadata on a download from the modal", async () => {
    const view = gallery(undefined, "report.txt");
    view.getTaskArtifact.mockResolvedValueOnce(bytes("a")).mockResolvedValueOnce(bytes("bad"));
    view.preview();
    await screen.findByText("a");
    const modal = within(screen.getByRole("dialog"));
    fireEvent.click(modal.getByRole("button", { name: "Download" }));
    expect((await modal.findByRole("alert")).textContent).toContain("report.txt is unavailable");
    expect(view.createObjectURL).not.toHaveBeenCalled();
  });

  it("never allocates a URL after unmount during digest verification", async () => {
    const view = gallery("00".repeat(32));
    const digest = deferred<ArrayBuffer>();
    const verify = vi.fn(() => digest.promise);
    vi.stubGlobal("crypto", { subtle: { digest: verify } });
    view.getTaskArtifact.mockResolvedValue(Object.assign(new Blob(["a"]), { arrayBuffer: async () => new ArrayBuffer(1) }));
    view.preview("a");
    await waitFor(() => expect(verify).toHaveBeenCalledTimes(1));
    view.unmount();
    expect(view.getTaskArtifact.mock.calls[0][2]?.aborted).toBe(true);
    await act(async () => digest.resolve(new ArrayBuffer(32)));
    expect(view.createObjectURL).not.toHaveBeenCalled();
  });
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

it("puts links and artifacts with their source rounds before the Task Result", () => {
  const task = makeTaskRecord("deliverable-rounds", {
    deliverable: makeDeliverable({
      ...withResult("Full report"),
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
  expect(screen.getAllByRole("heading", { level: 3 }).map(heading => heading.textContent))
    .toEqual(["Links", "Artifacts (1)", "Task Result"]);
  expect(screen.getByRole("button", { name: "Download report.md" }).getAttribute("aria-description")).toBe("Registered in Round 1");
  expect(screen.getByRole("link").getAttribute("aria-description")).toBe("Registered in Round 2");
  expect(screen.queryByText(/^Round \d+$/)).toBeNull();
});
