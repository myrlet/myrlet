/** Classify metadata for display. Preview uses a narrower allowlist. */
import type { ArtifactMetadata } from "../../api/types";

export type ArtifactKind = "markdown" | "code" | "diff" | "image" | "html" | "file";

/** One Artifact with the presentation facts derived from its name and media type. */
export interface TaskArtifact extends ArtifactMetadata {
  readonly kind: ArtifactKind;
  /** Lowercase extension without the dot; empty when the name has none. */
  readonly extension: string;
}

const MARKDOWN_EXTS = new Set(["md", "mdx"]);
const TEXT_EXTS = new Set(["txt", "log", "csv", "rst", "env", "conf"]);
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

const imageTypes = new Map([
  ["png", "image/png"], ["jpg", "image/jpeg"], ["jpeg", "image/jpeg"],
  ["webp", "image/webp"], ["gif", "image/gif"], ["svg", "image/svg+xml"],
]);
const documents = new Map([
  ["md", "text/markdown"], ["txt", "text/plain"], ["json", "application/json"],
  ["csv", "text/csv"], ["log", "text/plain"], ["html", "text/html"],
]);
const imageMimes = new Set(imageTypes.values());
const documentMimes = new Set(documents.values());

export interface ArtifactPreview {
  kind: "image" | "markdown" | "text" | "html";
  mime: string;
  limit: number;
}

/** Never promote an image or a text file to executable HTML based on a conflicting hint. */
export function artifactPreview(file: TaskArtifact): ArtifactPreview | null {
  const hint = file.mediaType?.split(";", 1)[0].trim().toLowerCase();
  const mime = imageTypes.get(file.extension) ?? documents.get(file.extension) ?? hint;
  if (!mime) return null;
  if (imageMimes.has(mime)) return { kind: "image", mime, limit: 10 * 1024 * 1024 };
  if (!documentMimes.has(mime)) return null;
  const kind = mime === "text/html" ? "html" : mime === "text/markdown" ? "markdown" : "text";
  return { kind, mime, limit: 2 * 1024 * 1024 };
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  const mib = kib / 1024;
  return `${mib.toFixed(1)} MiB`;
}

export function unavailableMessage(name: string): string {
  return `${name} is unavailable. The Hub keeps its metadata but cannot serve the file.`;
}

/** Downloads keep the original size-only fallback outside secure contexts. Previews fail closed. */
export async function matchesMetadata(blob: Blob, artifact: ArtifactMetadata, signal: AbortSignal, action: "download" | "preview") {
  if (blob.size !== artifact.sizeBytes) return false;
  if (!artifact.sha256 || !globalThis.crypto?.subtle || typeof blob.arrayBuffer !== "function") return action === "download";
  const bytes = await blob.arrayBuffer();
  if (signal.aborted) return false;
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  const hex = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
  return hex === artifact.sha256.toLowerCase();
}
