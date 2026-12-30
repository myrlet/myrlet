// @vitest-environment node

import { describe, expect, it } from "vitest";

import { makeTaskRecord } from "../../test/fixtures";
import {
  artifactExtension,
  artifactKind,
  artifactPreview,
  matchesMetadata,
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

  it("distinguishes HTML from plain code and diffs", () => {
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

it.each(["png", "jpg", "jpeg", "webp", "gif", "svg"])("previews %s with an allowlisted image type", extension => {
  const file = projectArtifact({ id: "a", name: `report.${extension.toUpperCase()}`, mediaType: null, sizeBytes: 1, sha256: "" });
  expect(artifactPreview(file)?.kind).toBe("image");
});

it("uses an HTML hint only where it does not upgrade a recognized passive preview", () => {
  const file = { id: "a", mediaType: "text/html; charset=UTF-8", sizeBytes: 1, sha256: "" };
  expect(artifactPreview(projectArtifact({ ...file, name: "demo" }))?.kind).toBe("html");
  expect(artifactPreview(projectArtifact({ ...file, name: "demo.txt" }))?.kind).toBe("text");
  expect(artifactPreview(projectArtifact({ ...file, name: "demo.svg" }))?.kind).toBe("image");
  expect(artifactPreview(projectArtifact({ ...file, name: "demo.bmp", mediaType: "image/bmp" }))).toBeNull();
});

it("verifies the exact bytes including same-size mismatches for both actions", async () => {
  const file = { id: "a", name: "text.txt", mediaType: null, sizeBytes: 3,
    sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" };
  const { signal } = new AbortController();
  for (const action of ["preview", "download"] as const) {
    expect(await matchesMetadata(new Blob(["abc"]), file, signal, action)).toBe(true);
    expect(await matchesMetadata(new Blob(["abd"]), file, signal, action)).toBe(false);
  }
});
