import { useState } from "react";
import {
  ArrowUpRight,
  ChevronRight,
  CircleDot,
  Download,
  File,
  FileArchive,
  FileCode2,
  FileImage,
  FileJson2,
  FileSpreadsheet,
  FileText,
  GitCommitHorizontal,
  GitPullRequest,
  Link2,
} from "lucide-react";

import type { ArtifactMetadata, TaskRecord } from "../../api/types";
import type { TaskDeliverable } from "../../model/taskDeliverables";
import { hasResult } from "../../model/taskResult";

const presentation = {
  pullRequest: [GitPullRequest, "Pull Request"],
  issue: [CircleDot, "Issue"],
  commit: [GitCommitHorizontal, "Commit"],
  file: [File, "File"],
  document: [FileText, "Document"],
  link: [Link2, "Link"],
} as const;

const CODE_EXTS = new Set([
  "ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "py", "go", "java",
  "c", "cc", "cpp", "h", "hpp", "sh", "bash", "zsh", "css", "scss",
  "html", "htm", "sql", "rb", "swift", "kt", "php", "lua", "zig",
]);
const DATA_EXTS = new Set(["json", "jsonl", "yaml", "yml", "toml", "xml", "ini", "env", "conf"]);
const SHEET_EXTS = new Set(["csv", "tsv", "xlsx", "xls", "parquet"]);
const IMAGE_EXTS = new Set(["png", "jpg", "jpeg", "gif", "svg", "webp", "ico", "bmp", "avif"]);
const ARCHIVE_EXTS = new Set(["zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar"]);
const DOC_EXTS = new Set(["md", "mdx", "txt", "pdf", "doc", "docx", "rtf", "log"]);

function fileIconFor(name: string, mediaType?: string | null) {
  const clean = name.split(/[?#]/)[0] ?? name;
  const dot = clean.lastIndexOf(".");
  const ext = dot >= 0 ? clean.slice(dot + 1).toLowerCase() : "";
  if (CODE_EXTS.has(ext)) return FileCode2;
  if (DATA_EXTS.has(ext) || mediaType?.includes("json")) return FileJson2;
  if (SHEET_EXTS.has(ext) || mediaType?.includes("csv")) return FileSpreadsheet;
  if (IMAGE_EXTS.has(ext) || mediaType?.startsWith("image/")) return FileImage;
  if (ARCHIVE_EXTS.has(ext)) return FileArchive;
  if (DOC_EXTS.has(ext) || mediaType?.includes("pdf") || mediaType?.startsWith("text/")) {
    return FileText;
  }
  return File;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  const mib = kib / 1024;
  return `${mib.toFixed(1)} MiB`;
}

function ResourceList({
  resources,
  ariaLabel,
  related = false,
}: {
  readonly resources: readonly TaskDeliverable[];
  readonly ariaLabel: string;
  readonly related?: boolean;
}) {
  return (
    <div className="resource-group" data-related={related || undefined}>
      <ul className="task-deliverable-list" aria-label={ariaLabel}>
        {resources.map((item) => {
          const [defaultIcon, kind] = presentation[item.kind];
          const url = new URL(item.href);
          const Icon = item.kind === "file" ? fileIconFor(item.title || url.pathname) : defaultIcon;
          const isRepo = /^(?:github\.com|gitlab\.com)$/i.test(url.hostname);
          const repo = isRepo ? url.pathname.split("/").slice(1, 3).join("/") : url.hostname;
          const label =
            item.kind === "pullRequest" && url.pathname.includes("/merge_requests/")
              ? "Merge Request"
              : kind;
          return (
            <li key={item.href}>
              <a
                className="task-deliverable"
                href={item.href}
                target="_blank"
                rel="noopener noreferrer"
                title={item.href}
              >
                <Icon className="task-deliverable-icon" size={15} strokeWidth={1.75} aria-hidden="true" />
                <span className="task-deliverable-copy">
                  <strong>{item.title}</strong>
                  <span>
                    {label} · {repo}
                  </span>
                </span>
                <ArrowUpRight size={14} aria-hidden="true" />
              </a>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function ArtifactList({
  artifacts,
  onDownload,
}: {
  readonly artifacts: readonly ArtifactMetadata[];
  readonly onDownload?: (artifact: ArtifactMetadata) => void;
}) {
  if (artifacts.length === 0) return null;
  return (
    <ul className="task-deliverable-list" aria-label="Artifacts">
      {artifacts.map((artifact) => {
        const Icon = fileIconFor(artifact.name, artifact.mediaType);
        return (
          <li key={artifact.id}>
            <a
              className="task-deliverable"
              href="#"
              title={`Download ${artifact.name}`}
              onClick={(event) => {
                event.preventDefault();
                onDownload?.(artifact);
              }}
            >
              <Icon className="task-deliverable-icon" size={15} strokeWidth={1.75} aria-hidden="true" />
              <span className="task-deliverable-copy">
                <strong>{artifact.name}</strong>
                <span>
                  {formatBytes(artifact.sizeBytes)}
                  {artifact.mediaType ? ` · ${artifact.mediaType}` : ""}
                </span>
              </span>
              <Download size={13} strokeWidth={1.75} aria-hidden="true" />
            </a>
          </li>
        );
      })}
    </ul>
  );
}

/** Outputs only: Summary, Artifacts, Links, and the Result Markdown. */
function resultExcerpt(markdown: string): string {
  const lines = markdown
    .split(/\r?\n/)
    .map((line) =>
      line
        .replace(/^#+\s*/, "")
        .replace(/^[-*+]\s+/, "")
        .replace(/`([^`]+)`/g, "$1")
        .replace(/\*\*([^*]+)\*\*/g, "$1")
        .trim(),
    )
    .filter((line) => line.length > 0 && !line.startsWith("```") && !line.startsWith("|---"));
  return lines.slice(0, 3).join(" · ");
}

export function TaskDeliverables({
  task,
  outputs,
  loaded,
  onOpenReport,
  onDownloadArtifact,
}: {
  readonly task: TaskRecord;
  readonly outputs: readonly TaskDeliverable[];
  readonly loaded: boolean;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
  readonly onDownloadArtifact?: (artifact: ArtifactMetadata) => void;
}) {
  const result = task.deliverable.result;
  const summary = task.deliverable.summary?.trim() ? task.deliverable.summary : null;
  const hasReport = hasResult(task);
  const fileLinks = outputs.filter((item) => item.kind === "file");
  const externalLinks = outputs.filter((item) => item.kind !== "file");
  const fileCount = task.deliverable.artifacts.length + fileLinks.length;
  const linkCount = externalLinks.length;
  const hasItems = fileCount > 0 || linkCount > 0;
  const hasBothGroups = fileCount > 0 && linkCount > 0;
  const isEmpty = !hasItems && !hasReport && !summary;
  const [open, setOpen] = useState(hasItems);

  if (isEmpty && loaded) {
    return (
      <section className="task-deliverables task-deliverables-empty" aria-label="Deliverables">
        <span className="task-inline-label">Deliverables</span>
        <span className="task-inline-muted">None yet</span>
      </section>
    );
  }

  const countParts = [
    fileCount > 0 ? `${fileCount} ${fileCount === 1 ? "file" : "files"}` : null,
    linkCount > 0 ? `${linkCount} ${linkCount === 1 ? "link" : "links"}` : null,
  ].filter(Boolean);

  /* When a full Result exists and there are no structured links/artifacts,
     elevate the Result preview with a clear View result trigger. */
  if (!hasItems && hasReport) {
    const excerpt = resultExcerpt(result?.markdown ?? "");
    return (
      <section className="task-deliverables task-result-callout" aria-label="Deliverables">
        <div className="task-result-callout-head">
          <span className="task-inline-label">Deliverables</span>
          <button
            type="button"
            className="button button-sm view-result"
            data-report-trigger="true"
            onClick={() => onOpenReport(result?.markdown ?? "", result?.recordedAtMs ?? null)}
          >
            <FileText size={13} aria-hidden="true" />
            <span>View result</span>
          </button>
        </div>
        {excerpt ? <p className="task-result-excerpt">{excerpt}</p> : null}
      </section>
    );
  }

  return (
    <section className="task-deliverables" aria-label="Deliverables">
      <details
        className="inline-deliverables"
        open={open}
        onToggle={(event) => setOpen(event.currentTarget.open)}
      >
        <summary className="inline-task-desc-summary">
          <ChevronRight size={13} className="inline-task-desc-chevron" aria-hidden="true" />
          <span className="inline-task-desc-title">Deliverables</span>
          {countParts.length > 0 ? (
            <span className="inline-task-desc-preview tabular">{countParts.join(" · ")}</span>
          ) : !open && summary ? (
            <span className="inline-task-desc-preview">{summary.split(/\r?\n/)[0]}</span>
          ) : null}
          {hasReport ? (
            <button
              type="button"
              className="task-section-link view-result"
              data-report-trigger="true"
              onClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
                onOpenReport(result?.markdown ?? "", result?.recordedAtMs ?? null);
              }}
            >
              <FileText size={13} aria-hidden="true" />
              View result
            </button>
          ) : null}
        </summary>
        {open ? (
          <div className="inline-deliverables-body">
            {fileCount > 0 ? (
              <div className="deliverable-category">
                {hasBothGroups ? <span className="deliverable-category-label">Files</span> : null}
                <ArtifactList artifacts={task.deliverable.artifacts} onDownload={onDownloadArtifact} />
                {fileLinks.length > 0 ? (
                  <ResourceList resources={fileLinks} ariaLabel="Deliverable files" />
                ) : null}
              </div>
            ) : null}
            {linkCount > 0 ? (
              <div className="deliverable-category">
                {hasBothGroups ? <span className="deliverable-category-label">Links</span> : null}
                <ResourceList resources={externalLinks} ariaLabel="Deliverable links" />
              </div>
            ) : null}
            {!hasItems && !hasReport && summary ? (
              <p className="task-section-summary">{summary}</p>
            ) : null}
          </div>
        ) : null}
      </details>
    </section>
  );
}

/** Related references (e.g. linked Issues), kept cleanly separate from Deliverables. */
export function TaskRelatedResources({ related }: { readonly related: readonly TaskDeliverable[] }) {
  if (related.length === 0) return null;

  return (
    <details className="inline-related-resources" open={related.length <= 2}>
      <summary className="inline-task-desc-summary">
        <ChevronRight size={13} className="inline-task-desc-chevron" aria-hidden="true" />
        <span className="inline-task-desc-title">Related resources</span>
        <span className="inline-task-desc-preview tabular">
          {related.length} {related.length === 1 ? "item" : "items"}
        </span>
      </summary>
      <div className="inline-related-resources-body">
        <ResourceList resources={related} ariaLabel="Related resources list" related />
      </div>
    </details>
  );
}
