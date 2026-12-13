import { useState } from "react";
import type { RefObject } from "react";
import { Copy, Download, File, FileCode2, FileImage, FileText } from "lucide-react";
import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import type { ArtifactMetadata, TaskRecord } from "../../api/types";
import { formatRelativeTime } from "../../format";

import { DetailSection } from "./DetailSection";
import { projectArtifact } from "./artifacts";
import type { ArtifactKind, TaskArtifact } from "./artifacts";

import { OutputLink } from "./OutputLink";
import { hasResult } from "../../model/taskResult";
import { classifyLink, outputsOf } from "../../model/triage";

import { TaskSheet } from "./TaskSheet";
import { MarkdownText } from "./MarkdownText";

const ARTIFACT_KIND_LABELS: Readonly<Record<ArtifactKind, string>> = {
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

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib.toFixed(1)} KiB`;
  const mib = kib / 1024;
  return `${mib.toFixed(1)} MiB`;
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
  const [preview, setPreview] = useState<ArtifactMetadata | null>(null);
  const [resultUrls, setResultUrls] = useState<string[]>([]);
  const linkKeys = new Set(links.map((link) => (link.kind === "external" ? link.url : link.fullLabel)));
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
  const report = markdown ?? summary?.trim();
  const reportLabel = markdown ? "Result" : "Harness summary";
  return (
    <div className="bench-outputs">
      {!!links.length && (
        <DetailSection title="Links">
          <ul className="output-links" aria-label="Deliverable links">
            {links.map((link) => (
              <li key={link.id}>
                <OutputLink link={link} />
                <button
                  className="icon-button"
                  title="Copy URL"
                  aria-label={`Copy URL for ${link.fullLabel}`}
                  onClick={() => onCopyText?.("URL", link.url)}
                >
                  <Copy size={13} />
                </button>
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
          <ul className="output-files flex flex-wrap gap-2" aria-label="Artifacts">
            {[...imageArtifacts, ...documentArtifacts].map((file) => {
              const artifact = projectArtifact(file);
              const Icon = file.mediaType === "application/pdf" ? FileText : ARTIFACT_ICONS[artifact.kind];
              // The Hub Result is renderable Markdown. Artifact bytes stay download-only.
              const matchesReport = !!markdown && artifact.kind === "markdown" && !!file.sha256 && file.sha256 === result?.sha256;
              return (
                <li className="max-w-full" key={file.id}>
                  <button
                    type="button"
                    className="bench-file"
                    disabled={!matchesReport && downloadingId !== null}
                    aria-label={`${matchesReport ? "Preview" : "Download"} ${file.name}`}
                    title={
                      matchesReport
                        ? "Preview matching Hub Result"
                        : `Download ${file.name} · ${file.mediaType || ARTIFACT_KIND_LABELS[artifact.kind]}`
                    }
                    onClick={() => (matchesReport ? setPreview(file) : download(artifact))}
                  >
                    <Icon size={14} />
                    <span className="truncate">{file.name}</span>
                    <small>{formatBytes(file.sizeBytes)}</small>
                    {!matchesReport && <Download size={12} />}
                  </button>
                </li>
              );
            })}
          </ul>
        </DetailSection>
      )}
      {report && (
        <DetailSection
          className="bench-result"
          title={reportLabel}
          actions={
            <>
              {markdown && result && (
                <time title={new Date(result.recordedAtMs).toLocaleString()}>
                  {formatRelativeTime(result.recordedAtMs)}
                </time>
              )}
              <button className="bench-copy" onClick={() => onCopyText?.(reportLabel, markdown ?? summary ?? "")}>
                <Copy size={13} />
                Copy
              </button>
            </>
          }
        >
          <MarkdownText markdown={report} onLinks={markdown ? setResultUrls : undefined} />
        </DetailSection>
      )}
      {preview && markdown && preview.sha256 === result?.sha256 && (
        <TaskSheet
          title={preview.name}
          close={() => setPreview(null)}
          actions={
            <>
              <button className="bench-copy" onClick={() => onCopyText?.("Result", markdown)}>
                <Copy size={13} />
                Copy
              </button>
              <button
                className="bench-copy"
                disabled={downloadingId !== null}
                onClick={() => download(projectArtifact(preview))}
              >
                <Download size={13} />
                Download
              </button>
            </>
          }
        >
          {error && <p role="alert">{error}</p>}
          <MarkdownText markdown={markdown} />
        </TaskSheet>
      )}
    </div>
  );
}
