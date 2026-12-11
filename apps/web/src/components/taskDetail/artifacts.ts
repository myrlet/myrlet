/**
 * Typed projections of a Task's confirmed Artifacts.
 *
 * The Hub returns display metadata only; bytes are fetched separately through
 * the same-origin, authorized `getTaskArtifact` route. Classification decides
 * presentation, never trust: HTML and SVG are never rendered as documents or
 * images, and every preview is decoded as bounded plain text.
 */

import type { ArtifactMetadata, TaskRecord } from "../../api/types";

export type ArtifactKind =
  | "markdown"
  | "text"
  | "code"
  | "json"
  | "image"
  | "archive"
  | "binary";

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
  "html", "htm", "sql", "rb", "swift", "kt", "php", "lua", "zig",
]);
const IMAGE_EXTS = new Set(["png", "jpg", "jpeg", "gif", "svg", "webp", "ico", "bmp", "avif"]);
const ARCHIVE_EXTS = new Set(["zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar"]);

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
  if (MARKDOWN_EXTS.has(ext)) return "markdown";
  if (JSON_EXTS.has(ext)) return "json";
  if (CODE_EXTS.has(ext)) return "code";
  if (TEXT_EXTS.has(ext)) return "text";
  if (IMAGE_EXTS.has(ext)) return "image";
  if (ARCHIVE_EXTS.has(ext)) return "archive";

  const type = mediaType?.toLowerCase() ?? "";
  if (type === "text/markdown" || type === "text/x-markdown") return "markdown";
  if (type === "application/json" || type.endsWith("+json")) return "json";
  if (type.startsWith("image/")) return "image";
  if (type.includes("zip") || type.includes("tar") || type.includes("compressed")) {
    return "archive";
  }
  if (type.startsWith("text/")) return "text";
  return "binary";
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
): kind is "markdown" | "text" | "code" | "json" {
  return kind === "markdown" || kind === "text" || kind === "code" || kind === "json";
}

/** Hard cap on bytes decoded for an inline preview; larger files download instead. */
export const ARTIFACT_PREVIEW_MAX_BYTES = 256 * 1024;
