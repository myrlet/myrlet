import { useEffect, useRef, useState } from "react";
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

function unavailableMessage(name: string): string {
  return `${name} is unavailable. The Hub keeps its metadata but cannot serve the file.`;
}

/**
 * Listed metadata does not guarantee a download: the Hub keeps confirmed metadata when the
 * stored file is missing or fails verification and answers `404` for the bytes. Such an
 * Artifact stays listed, marked unavailable; selecting it again retries the read.
 */
function useArtifactDownload(taskId: string, clientRef: RefObject<HubClient | null> | undefined) {
  const request = useRef<AbortController | null>(null);
  useEffect(() => {
    setError(null);
    setDownloadingId(null);
    setUnavailable(new Set());
    return () => request.current?.abort();
  }, [taskId]);
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [unavailable, setUnavailable] = useState<ReadonlySet<string>>(() => new Set());
  const keyOf = (artifact: ArtifactMetadata) => `${taskId}\n${artifact.id}\n${artifact.sha256}`;
  const mark = (artifact: ArtifactMetadata, missing: boolean) =>
    setUnavailable((current) => {
      const key = keyOf(artifact);
      if (current.has(key) === missing) return current;
      const next = new Set(current);
      if (missing) next.add(key);
      else next.delete(key);
      return next;
    });

  const download = (artifact: TaskArtifact): void => {
    const client = clientRef?.current ?? null;
    if (client === null) {
      setError("Download needs an active Hub session.");
      return;
    }
    if (downloadingId !== null) return;
    setError(null);
    const controller = new AbortController();
    request.current = controller;
    const current = () => !controller.signal.aborted && clientRef?.current === client;
    setDownloadingId(artifact.id);
    void client
      .getTaskArtifact(taskId, artifact.id, controller.signal)
      .then((blob) => {
        if (!current()) return;
        // Never save a body that does not match the confirmed metadata.
        if (blob.size !== artifact.sizeBytes) {
          mark(artifact, true);
          setError(unavailableMessage(artifact.name));
          return;
        }
        mark(artifact, false);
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
        if (!current()) return;
        if (cause instanceof HubApiError && cause.status === 404) {
          mark(artifact, true);
          setError(unavailableMessage(artifact.name));
          return;
        }
        setError(cause instanceof Error ? cause.message : "The Artifact could not be downloaded.");
      })
      .finally(() => { if (current()) setDownloadingId(null); });
  };

  return {
    download,
    downloadingId,
    error,
    dismissError: () => setError(null),
    isUnavailable: (artifact: ArtifactMetadata) => unavailable.has(keyOf(artifact)),
  };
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
  const { download, downloadingId, error, dismissError, isUnavailable } = useArtifactDownload(task.id, clientRef);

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
              const unavailable = !matchesReport && isUnavailable(file);
              return (
                <li className="max-w-full" key={file.id}>
                  <button
                    type="button"
                    className="bench-file"
                    disabled={!matchesReport && downloadingId !== null}
                    data-unavailable={unavailable || undefined}
                    aria-label={`${matchesReport ? "Preview" : "Download"} ${file.name}${unavailable ? " (unavailable)" : ""}`}
                    title={
                      matchesReport
                        ? "Preview matching Hub Result"
                        : unavailable
                          ? `${file.name} is unavailable on the Hub · select to try again`
                          : `Download ${file.name} · ${file.mediaType || ARTIFACT_KIND_LABELS[artifact.kind]}`
                    }
                    onClick={() => (matchesReport ? setPreview(file) : download(artifact))}
                  >
                    <Icon size={14} />
                    <span className="truncate">{file.name}</span>
                    <small>{formatBytes(file.sizeBytes)}</small>
                    {unavailable ? <small>Unavailable</small> : !matchesReport && <Download size={12} />}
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
                title={isUnavailable(preview) ? `${preview.name} is unavailable on the Hub · select to try again` : undefined}
                onClick={() => download(projectArtifact(preview))}
              >
                <Download size={13} />
                Download
                {isUnavailable(preview) && <small>Unavailable</small>}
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
