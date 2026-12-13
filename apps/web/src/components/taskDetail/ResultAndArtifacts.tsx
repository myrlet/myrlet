import { useState } from "react";
import type { RefObject } from "react";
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
} from "lucide-react";

import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import type { ArtifactMetadata, TaskRecord } from "../../api/types";
import { formatRelativeTime } from "../../format";
import type { TaskDeliverable } from "../../model/taskDeliverables";

import { DetailSection } from "./DetailSection";
import { projectArtifact } from "./artifacts";
import type { ArtifactKind, TaskArtifact } from "./artifacts";

import { OutputLink } from "../TaskCard";
import { hasResult } from "../../model/taskResult";
import { classifyLink, outputsOf } from "../../model/triage";

import { MarkdownText } from "./MarkdownText";

export const ARTIFACT_KIND_LABELS: Readonly<Record<ArtifactKind, string>> = {
  markdown: "Markdown",
  code: "Code",
  diff: "Diff",
  image: "Image",
  html: "HTML",
  file: "File",
};

const ARTIFACT_ICONS: Readonly<Record<ArtifactKind, typeof File>> = {
  markdown: FileText,
  code: FileCode2,
  diff: FileCode2,
  image: FileImage,
  html: FileCode2,
  file: File,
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
            item.kind === "pullRequest" && url.pathname.includes("/merge_requests/") ? "Merge Request" : kind;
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

function useArtifactDownload(taskId: string, clientRef: RefObject<HubClient | null> | undefined) {
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const download = (artifact: TaskArtifact): void => {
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

export function ResultAndArtifacts({
  task,
  clientRef,
  onCopyText,
}: {
  task: TaskRecord;
  clientRef?: RefObject<HubClient | null>;
  onCopyText?: (label: string, text: string) => void;
}) {
  const { result, summary } = task.deliverable;
  const { imageArtifacts, documentArtifacts, links, totalArtifacts } = outputsOf(task.deliverable);
  const [resultUrls, setResultUrls] = useState<string[]>([]);
  const linkKeys = new Set(links.map((link) => link.kind === "external" ? link.url : link.fullLabel));
  for (const url of result ? resultUrls : []) {
    const link = classifyLink({ id: url, url, title: null });
    if (!link || link.kind === "external" || linkKeys.has(link.fullLabel)) continue;
    linkKeys.add(link.fullLabel);
    links.push(link);
  }
  const { download, downloadingId, error, dismissError } = useArtifactDownload(task.id, clientRef);

  const markdown = result && hasResult(task) ? result.markdown : null;
  if (!markdown && !summary?.trim() && !links.length && !totalArtifacts) {
    return (
      <p className="reading-empty" role="status">
        No result or artifacts yet.
      </p>
    );
  }
  function downloadButton(file: ArtifactMetadata) {
    return (
      <button
        className="icon-button"
        disabled={downloadingId !== null}
        aria-label={`Download ${file.name}`}
        title="Download"
        onClick={() => download(projectArtifact(file))}
      >
        <Download size={14} />
      </button>
    );
  }
  return (
    <div className="bench-outputs">
      {(markdown || summary?.trim()) && (
        <DetailSection
          className="bench-result"
          title={markdown ? "Result" : "Harness summary"}
          actions={
            <>
              {markdown && result && (
                <time title={new Date(result.recordedAtMs).toLocaleString()}>
                  {formatRelativeTime(result.recordedAtMs)}
                </time>
              )}
              <button
                className="bench-copy"
                onClick={() => onCopyText?.(markdown ? "Result" : "Harness summary", markdown ?? summary ?? "")}
              >
                <Copy size={13} />
                Copy
              </button>
            </>
          }
        >
          {markdown && <MarkdownText markdown={markdown} onLinks={setResultUrls} />}
          {summary?.trim() &&
            (markdown ? (
              <details className="bench-summary">
                <summary>Harness summary</summary>
                <MarkdownText markdown={summary} />
              </details>
            ) : (
              <MarkdownText markdown={summary} />
            ))}
        </DetailSection>
      )}
      {!!links.length && (
        <DetailSection title="Links">
          <ul className="output-links" aria-label="Deliverable links">
            {links.map((link) => (
              <li key={link.id}>
                <OutputLink link={link} />
              </li>
            ))}
          </ul>
        </DetailSection>
      )}
      {!!totalArtifacts && (
        <DetailSection title={`Artifacts (${totalArtifacts})`}>
          {error && (
            <div role="alert">
              {error}{" "}
              <button className="bench-copy" onClick={dismissError}>
                Dismiss
              </button>
            </div>
          )}
          {[...imageArtifacts, ...documentArtifacts].map((file) => {
            const artifact = projectArtifact(file);
            const Icon = file.mediaType === "application/pdf" ? FileText : ARTIFACT_ICONS[artifact.kind];
            return (
              <div key={file.id} className="bench-file">
                <div>
                  <Icon size={16} />
                  <span className="truncate" title={file.name}>
                    {file.name}
                  </span>
                  <small>
                    {file.mediaType || ARTIFACT_KIND_LABELS[artifact.kind]} · {formatBytes(file.sizeBytes)}
                  </small>
                  {downloadButton(file)}
                </div>
              </div>
            );
          })}
        </DetailSection>
      )}
    </div>
  );
}
