/**
 * Shared Result & Artifacts module for the narrow Overview and the expanded
 * workbench.
 *
 * Three Hub-sourced parts are presented without conflating them:
 *
 * - **Hub Result** — Harness-written Markdown, shown as a clamped preview with
 *   Copy and an explicit full reader action.
 * - **Harness summary** — the last native assistant text, labeled as native and
 *   never treated as the Result.
 * - **Artifacts** — confirmed file metadata with a bounded, text-only preview.
 *   Bytes are fetched through the same-origin authorized route and never
 *   executed or rendered as HTML. Unsupported kinds fall back to metadata plus
 *   download.
 *
 * Deliverable links stay grouped and every row still navigates out. The section
 * renders nothing unless it actually has a summary, Result, Artifact, or Link;
 * callers that need an empty placeholder pass `emptyFallback`.
 */

import { lazy, Suspense, useState } from "react";
import type { ReactNode, RefObject } from "react";
import {
  ArrowUpRight,
  ChevronRight,
  CircleDot,
  Copy,
  Download,
  File,
  FileArchive,
  FileCode2,
  FileImage,
  FileSpreadsheet,
  FileText,
  GitCommitHorizontal,
  GitPullRequest,
  Link2,
  RotateCcw,
} from "lucide-react";

import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import type { ArtifactMetadata, TaskRecord } from "../../api/types";
import type { TaskDeliverable } from "../../model/taskDeliverables";
import { hasResultMarkdown } from "../../model/taskResult";
import { ArtifactPreviewRenderer } from "./ArtifactPreviewRenderer";
import { isPreviewableKind, taskArtifacts } from "./artifacts";
import type { ArtifactKind, TaskArtifact } from "./artifacts";
import "./result-artifacts.css";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

export const ARTIFACT_KIND_LABELS: Readonly<Record<ArtifactKind, string>> = {
  markdown: "Markdown", code: "Code", diff: "Diff", image: "Image", html: "HTML", file: "File",
};

const ARTIFACT_ICONS: Readonly<Record<ArtifactKind, typeof File>> = {
  markdown: FileText, code: FileCode2, diff: FileCode2, image: FileImage, html: FileCode2, file: File,
};

const presentation = {
  pullRequest: [GitPullRequest, "Pull Request"],
  issue: [CircleDot, "Issue"],
  commit: [GitCommitHorizontal, "Commit"],
  file: [File, "File"],
  document: [FileText, "Document"],
  link: [Link2, "Link"],
} as const;

const SHEET_EXTS = new Set(["csv", "tsv", "xlsx", "xls", "parquet"]);

function fileIconFor(name: string, mediaType?: string | null) {
  const clean = name.split(/[?#]/)[0] ?? name;
  const dot = clean.lastIndexOf(".");
  const ext = dot >= 0 ? clean.slice(dot + 1).toLowerCase() : "";
  if (SHEET_EXTS.has(ext) || mediaType?.includes("csv")) return FileSpreadsheet;
  if (mediaType?.startsWith("image/")) return FileImage;
  if (ext === "zip" || ext === "tar" || ext === "gz") return FileArchive;
  return File;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  const mib = kib / 1024;
  return `${mib.toFixed(1)} MiB`;
}

function verifyLocalHref(href: string): URL | null {
  try {
    const url = new URL(href);
    return ["http:", "https:"].includes(url.protocol) ? url : null;
  } catch {
    return null;
  }
}

/** One bounded plain-text preview of Result Markdown: at most three lines. */
export function resultPreviewText(markdown: string, lineLimit = 3): string {
  return markdown
    .split(/\r?\n/)
    .map((line) =>
      line
        .replace(/^#+\s*/, "")
        .replace(/^[-*+]\s+/, "")
        .replace(/`([^`]+)`/g, "$1")
        .replace(/\*\*([^*]+)\*\*/g, "$1")
        .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
        .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
        .trim(),
    )
    .filter((line) => line.length > 0 && !line.startsWith("```") && !line.startsWith("|---"))
    .slice(0, lineLimit)
    .join("\n");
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
          const url = verifyLocalHref(item.href);
          if (url === null) return null;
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

function ArtifactRow({
  taskId,
  artifact,
  clientRef,
  onDownload,
  downloading,
}: {
  readonly taskId: string;
  readonly artifact: TaskArtifact;
  readonly clientRef: RefObject<HubClient | null> | undefined;
  readonly onDownload: (artifact: TaskArtifact) => void;
  readonly downloading: boolean;
}) {
  const [open, setOpen] = useState(false);
  const Icon = ARTIFACT_ICONS[artifact.kind];
  return (
    <li>
      <div className="artifact-row" data-open={open ? "true" : undefined}>
        <button
          type="button"
          className="task-deliverable artifact-row-summary"
          aria-expanded={open}
          title={`${open ? "Hide" : "Show"} preview of ${artifact.name}`}
          onClick={() => setOpen((current) => !current)}
        >
          <Icon className="task-deliverable-icon" size={15} strokeWidth={1.75} aria-hidden="true" />
          <span className="task-deliverable-copy">
            <strong>{artifact.name}</strong>
            <span>
              {ARTIFACT_KIND_LABELS[artifact.kind]} · {formatBytes(artifact.sizeBytes)}
              {artifact.mediaType ? ` · ${artifact.mediaType}` : ""}
            </span>
          </span>
          <ChevronRight className="artifact-row-chevron" size={13} aria-hidden="true" />
        </button>
        {open ? (
          <div className="artifact-row-body">
            <ArtifactPreviewRenderer
              taskId={taskId}
              artifact={artifact}
              clientRef={clientRef}
              onDownload={onDownload}
            />
            {isPreviewableKind(artifact.kind) ? (
              <button
                type="button"
                className="task-section-link artifact-download"
                disabled={downloading}
                onClick={() => onDownload(artifact)}
              >
                <Download size={12} strokeWidth={1.75} aria-hidden="true" />
                {downloading ? "Downloading…" : "Download file"}
              </button>
            ) : null}
          </div>
        ) : null}
      </div>
    </li>
  );
}

function ResultBlock({
  markdown,
  recordedAtMs,
  onOpenReport,
  onCopyText,
}: {
  readonly markdown: string;
  readonly recordedAtMs: number | null;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null, source?: "summary") => void;
  readonly onCopyText?: (label: string, text: string) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const preview = resultPreviewText(markdown);
  const hasMore = preview.length < markdown.trim().length;

  return (
    <div className="ra-result">
      <div className="ra-head">
        <span className="ra-kicker">Hub Result</span>
        {recordedAtMs !== null ? (
          <span className="ra-meta tabular">
            Recorded {new Date(recordedAtMs).toLocaleString()}
          </span>
        ) : null}
        <span className="ra-actions">
          {onCopyText === undefined ? null : (
            <button
              type="button"
              className="ra-action"
              title="Copy the exact Result Markdown"
              onClick={() => onCopyText("Result", markdown)}
            >
              <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
              <span>Copy</span>
            </button>
          )}
          <button
            type="button"
            className="task-section-link ra-open"
            data-report-trigger="true"
            onClick={() => onOpenReport(markdown, recordedAtMs)}
          >
            <FileText size={13} aria-hidden="true" />
            View result
          </button>
        </span>
      </div>
      {expanded ? (
        <div className="ra-markdown">
          <Suspense fallback={<p className="ra-clamp">{preview}</p>}>
            <ResultMarkdown markdown={markdown} />
          </Suspense>
        </div>
      ) : (
        <p className="ra-clamp">{preview || "The Result has no readable text."}</p>
      )}
      {hasMore || expanded ? (
        <button
          type="button"
          className="task-section-link ra-expand"
          aria-expanded={expanded}
          onClick={() => setExpanded((current) => !current)}
        >
          {expanded ? "Collapse result" : "Show full result"}
        </button>
      ) : null}
    </div>
  );
}

function SummaryBlock({
  summary,
  onOpenReport,
  onCopyText,
}: {
  readonly summary: string;
  readonly onOpenReport: (text: string, at: number | null, source?: "summary") => void;
  readonly onCopyText?: (label: string, text: string) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const hasMore = summary.length > 220 || summary.split(/\r?\n/).length > 3;

  return (
    <div className="ra-summary">
      <div className="ra-head">
        <span className="ra-kicker">Harness summary</span>
        <button type="button" className="ra-action" data-report-trigger="true" onClick={() => onOpenReport(summary, null, "summary")}>Open full summary</button>
        {onCopyText === undefined ? null : (
          <span className="ra-actions">
            <button
              type="button"
              className="ra-action"
              title="Copy the native Harness summary"
              onClick={() => onCopyText("Harness summary", summary)}
            >
              <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
              <span>Copy</span>
            </button>
          </span>
        )}
      </div>
      <p className="ra-summary-text" data-expanded={expanded ? "true" : undefined}>
        {summary}
      </p>
      {hasMore ? (
        <button
          type="button"
          className="task-section-link ra-expand"
          aria-expanded={expanded}
          onClick={() => setExpanded((current) => !current)}
        >
          {expanded ? "Show less" : "Show more"}
        </button>
      ) : null}
    </div>
  );
}

function useArtifactDownload(
  taskId: string,
  clientRef: RefObject<HubClient | null> | undefined,
  onDownloadArtifact: ((artifact: ArtifactMetadata) => void) | undefined,
) {
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const download = (artifact: TaskArtifact): void => {
    if (onDownloadArtifact !== undefined) {
      onDownloadArtifact(artifact);
      return;
    }
    const client = clientRef?.current ?? null;
    if (client === null) {
      setError("Download needs an active Hub session.");
      return;
    }
    if (downloadingId !== null) return;
    setError(null);
    setDownloadingId(artifact.id);
    void client
      .getTaskArtifact(taskId, artifact.id)
      .then((blob) => {
        const url = URL.createObjectURL(blob);
        const anchor = document.createElement("a");
        anchor.href = url;
        anchor.download = artifact.name;
        document.body.appendChild(anchor);
        anchor.click();
        anchor.remove();
        URL.revokeObjectURL(url);
      })
      .catch((cause: unknown) => {
        setError(
          cause instanceof HubApiError && cause.status === 404
            ? "These Artifact bytes are no longer available."
            : cause instanceof Error
              ? cause.message
              : "The Artifact could not be downloaded.",
        );
      })
      .finally(() => setDownloadingId(null));
  };

  return { download, downloadingId, error, dismissError: () => setError(null) };
}

export interface ResultAndArtifactsProps {
  readonly task: TaskRecord;
  /** Explicit Deliverable Links, e.g. from `useTaskDeliverables`. */
  readonly outputs?: readonly TaskDeliverable[];
  readonly loaded?: boolean;
  /**
   * Render an empty-state label instead of nothing when no summary, Result,
   * Artifact, or Link exists. `TaskDeliverables` keeps this on for its legacy
   * callers; the Overview leaves it off.
   */
  readonly showEmptyState?: boolean;
  /** Live Hub client, used to preview and download Artifact bytes when no callback exists. */
  readonly clientRef?: RefObject<HubClient | null>;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null, source?: "summary") => void;
  readonly onCopyText?: (label: string, text: string) => void;
  readonly onDownloadArtifact?: (artifact: ArtifactMetadata) => void;
  /** Render this instead of nothing when no summary, Result, Artifact, or Link exists. */
  readonly emptyFallback?: ReactNode;
}

export function ResultAndArtifacts({
  task,
  outputs = [],
  clientRef,
  onOpenReport,
  onCopyText,
  onDownloadArtifact,
  emptyFallback,
  showEmptyState = false,
}: ResultAndArtifactsProps) {
  const result = task.deliverable.result;
  const hasResult = hasResultMarkdown(result?.markdown);
  const summary = task.deliverable.summary?.trim() ? task.deliverable.summary.trim() : null;
  const artifacts = taskArtifacts(task);
  const fileLinks = outputs.filter((item) => item.kind === "file");
  const externalLinks = outputs.filter((item) => item.kind !== "file");
  const { download, downloadingId, error, dismissError } = useArtifactDownload(
    task.id,
    clientRef,
    onDownloadArtifact,
  );

  const isEmpty =
    !hasResult && summary === null && artifacts.length === 0 && outputs.length === 0;

  if (isEmpty) {
    if (!showEmptyState) return null;
    return (
      <section className="task-result-artifacts task-result-artifacts-empty" aria-label="Result and artifacts">
        {emptyFallback ?? (
          <p className="ra-empty">
            <span className="task-inline-label">Result &amp; artifacts</span>
            <span className="task-inline-muted">None yet</span>
          </p>
        )}
      </section>
    );
  }

  return (
    <section className="task-result-artifacts" aria-label="Result and artifacts">
      {hasResult || summary !== null ? (
        <div className="ra-text">
          {hasResult && result !== null ? (
            <ResultBlock
              markdown={result.markdown}
              recordedAtMs={result.recordedAtMs ?? null}
              onOpenReport={onOpenReport}
              onCopyText={onCopyText}
            />
          ) : null}
          {summary !== null ? <SummaryBlock summary={summary} onOpenReport={onOpenReport} onCopyText={onCopyText} /> : null}
        </div>
      ) : null}

      {artifacts.length > 0 ? (
        <div className="ra-group" role="group" aria-label="Artifacts">
          <span className="ra-group-title">
            Artifacts <span className="ra-count tabular">{artifacts.length}</span>
          </span>
          <ul className="task-deliverable-list" aria-label="Artifacts">
            {artifacts.map((artifact) => (
              <ArtifactRow
                key={artifact.id}
                taskId={task.id}
                artifact={artifact}
                clientRef={clientRef}
                onDownload={download}
                downloading={downloadingId === artifact.id}
              />
            ))}
          </ul>
        </div>
      ) : null}

      {fileLinks.length > 0 ? (
        <div className="ra-group" role="group" aria-label="Deliverable files">
          <span className="ra-group-title">Files</span>
          <ResourceList resources={fileLinks} ariaLabel="Deliverable files" />
        </div>
      ) : null}

      {externalLinks.length > 0 ? (
        <div className="ra-group" role="group" aria-label="Deliverable links">
          <span className="ra-group-title">Links</span>
          <ResourceList resources={externalLinks} ariaLabel="Deliverable links" />
        </div>
      ) : null}

      {error !== null ? (
        <p className="ra-download-error" role="status">
          {error}
          <button
            type="button"
            className="ra-action"
            onClick={dismissError}
            aria-label="Dismiss download error"
          >
            <RotateCcw size={11} aria-hidden="true" />
          </button>
        </p>
      ) : null}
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
