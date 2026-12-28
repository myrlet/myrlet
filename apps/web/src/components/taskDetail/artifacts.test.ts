// @vitest-environment node

import { describe, expect, it } from "vitest";

import { makeTaskRecord } from "../../test/fixtures";
import {
  artifactExtension,
  artifactKind,
  projectArtifact,
} from "./artifacts";

describe("artifact classification", () => {
  it("reads the extension after the last dot and ignores a query string", () => {
    expect(artifactExtension("build.tar.gz")).toBe("gz");
    expect(artifactExtension("notes.md?raw=1")).toBe("md");
    expect(artifactExtension("Makefile")).toBe("");
  });

  it("classifies by extension before media type", () => {
    expect(artifactKind("report.md", "application/octet-stream")).toBe("markdown");
    expect(artifactKind("bundle.zip", "application/octet-stream")).toBe("file");
    expect(artifactKind("main.rs")).toBe("code");
    expect(artifactKind("data.jsonl")).toBe("code");
    expect(artifactKind("notes.txt")).toBe("code");
    expect(artifactKind("logo.svg")).toBe("image");
  });

  it("falls back to the media type, then to binary", () => {
    expect(artifactKind("payload", "text/markdown")).toBe("markdown");
    expect(artifactKind("payload", "application/vnd.api+json")).toBe("code");
    expect(artifactKind("payload", "image/webp")).toBe("image");
    expect(artifactKind("payload", "text/csv")).toBe("code");
    expect(artifactKind("payload", "application/octet-stream")).toBe("file");
    expect(artifactKind("payload", null)).toBe("file");
  });

  it("keeps markup and images out of rendered documents", () => {
    /* HTML and SVG expose file metadata. */
    expect(artifactKind("page.html")).toBe("html");
    expect(artifactKind("change.patch")).toBe("diff");
  });

  it("projects the deliverable into typed Artifacts with file metadata", () => {
    const task = makeTaskRecord("typed", {
      deliverable: {
        result: null,
        artifacts: [
          { id: "a1", name: "report.md", mediaType: "text/markdown", sizeBytes: 10, sha256: "a".repeat(64) },
          { id: "a2", name: "bundle.zip", mediaType: "application/zip", sizeBytes: 9, sha256: "b".repeat(64) },
        ],
        links: [],
      },
    });
    expect(task.deliverable.artifacts.map(projectArtifact).map((item) => item.kind)).toEqual(["markdown", "file"]);
    expect(projectArtifact(task.deliverable.artifacts[0]).extension).toBe("md");
  });
});
