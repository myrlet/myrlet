/**
 * Typed projections of a Task's confirmed Artifacts.
 *
 * The Hub returns display metadata only; bytes are fetched separately through
 * the same-origin, authorized `getTaskArtifact` route. Classification decides
 * presentation, never trust: HTML and SVG are never rendered as documents or
 * images, and every preview is decoded as bounded plain text.
 */

import type { ArtifactMetadata, TaskRecord } from "../../api/types";

export type ArtifactKind = "markdown" | "code" | "diff" | "image" | "html" | "file";

/** One Artifact with the presentation facts derived from its name and media type. */
export interface TaskArtifact extends ArtifactMetadata {
  readonly kind: ArtifactKind;
  /** Lowercase extension without the dot; empty when the name has none. */
  readonly extension: string;
}

const MARKDOWN_EXTS = new Set(["md", "mdx"]);
const TEXT_EXTS = new Set(["txt", "log", "rst", "env", "conf"]);
const JSON_EXTS = new Set(["json", "jsonl", "ndjson", "yaml", "yml", "toml", "xml"]);
const CODE_EXTS = new Set([
  "ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "py", "go", "java",
  "c", "cc", "cpp", "h", "hpp", "sh", "bash", "zsh", "css", "scss",
   "sql", "rb", "swift", "kt", "php", "lua", "zig",
]);
const IMAGE_EXTS = new Set(["png", "jpg", "jpeg", "gif", "svg", "webp", "ico", "bmp", "avif"]);


/** The name after the last dot, lowercased; query strings are ignored. */
export function artifactExtension(name: string): string {
  const clean = name.split(/[?#]/)[0] ?? name;
  const dot = clean.lastIndexOf(".");
  return dot >= 0 ? clean.slice(dot + 1).toLowerCase() : "";
}

/**
 * Present an Artifact by extension first, then media type. SVG is classified as
 * an image so it is shown as metadata only; it is never executed or inlined.
 */
export function artifactKind(
  name: string,
  mediaType?: string | null,
): ArtifactKind {
  const ext = artifactExtension(name);
  const type = mediaType?.split(";", 1)[0].trim().toLowerCase() ?? "";
  if (ext === "html" || ext === "htm" || type === "text/html") return "html";
  if (ext === "diff" || ext === "patch" || type === "text/x-diff") return "diff";
  if (MARKDOWN_EXTS.has(ext) || type.includes("markdown")) return "markdown";
  if (IMAGE_EXTS.has(ext) || type.startsWith("image/")) return "image";
  if (CODE_EXTS.has(ext) || TEXT_EXTS.has(ext) || JSON_EXTS.has(ext) || type.startsWith("text/") || type.endsWith("json")) return "code";
  return "file";
}

export function projectArtifact(artifact: ArtifactMetadata): TaskArtifact {
  return {
    ...artifact,
    kind: artifactKind(artifact.name, artifact.mediaType),
    extension: artifactExtension(artifact.name),
  };
}

export function taskArtifacts(task: TaskRecord): readonly TaskArtifact[] {
  return task.deliverable.artifacts.map(projectArtifact);
}

/** Kinds whose bytes render safely as bounded plain text in the browser. */
export function isPreviewableKind(
  kind: ArtifactKind,
): kind is "markdown" | "code" {
  return kind === "markdown" || kind === "code";
}

/** Hard cap on bytes decoded for an inline preview; larger files download instead. */
export const ARTIFACT_PREVIEW_MAX_BYTES = 256 * 1024;
