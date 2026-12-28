import { IconButton } from "../../shared/ui/Button";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { Copy, Download, Eye, File, FileCode2, FileImage, FileText, X } from "lucide-react";
import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import type { ArtifactMetadata, TaskRecord } from "../../api/types";
import { formatRelativeTime } from "../../format";

import { DetailSection } from "./DetailSection";
import { projectArtifact } from "./artifacts";
import type { ArtifactKind, TaskArtifact } from "./artifacts";

import { ResultSections } from "./ResultSections";
import { OutputLink } from "./OutputLink";
import { hasResult } from "../../model/taskResult";
import { outputsOf } from "../../model/triage";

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
      .then(async (blob) => {
        if (!current()) return;
        // Never save a body that does not match the confirmed metadata.
        if (blob.size !== artifact.sizeBytes) {
          mark(artifact, true);
          setError(unavailableMessage(artifact.name));
          return;
        }
        if (artifact.sha256 && typeof crypto !== "undefined" && crypto.subtle && typeof blob.arrayBuffer === "function") {
          const digest = await crypto.subtle.digest("SHA-256", await blob.arrayBuffer());
          if (!current()) return;
          const hex = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
          if (hex.toLowerCase() !== artifact.sha256.toLowerCase()) {
            mark(artifact, true);
            setError(unavailableMessage(artifact.name));
            return;
          }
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
  const { result } = task.deliverable;
  const { imageArtifacts, documentArtifacts, links, totalArtifacts } = outputsOf(task.deliverable);
  const report = useRef<HTMLDivElement>(null);
  const [sections, setSections] = useState<HTMLElement[]>([]);
  const { download, downloadingId, error, dismissError, isUnavailable } = useArtifactDownload(task.id, clientRef);
  const [preview, setPreview] = useState<{
    readonly id: string;
    readonly name: string;
    readonly url: string;
    readonly artifact: TaskArtifact;
  } | null>(null);
  const [previewLoadingId, setPreviewLoadingId] = useState<string | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const previewRequest = useRef<{ controller: AbortController; artifact: TaskArtifact } | null>(null);
  const previewUrlRef = useRef<string | null>(null);
  const releasePreview = () => {
    previewRequest.current?.controller.abort();
    previewRequest.current = null;
    if (previewUrlRef.current) {
      URL.revokeObjectURL(previewUrlRef.current);
      previewUrlRef.current = null;
    }
  };
  const clearPreview = () => {
    releasePreview();
    setPreviewLoadingId(null);
    setPreview(null);
    setPreviewError(null);
  };
  const previewClient = clientRef?.current;
  useLayoutEffect(() => {
    clearPreview();
    return releasePreview;
  }, [task.id, previewClient]);
  useLayoutEffect(() => {
    // A deliverable refresh can remove a file without unmounting this Task.
    // A visible image and an in-flight replacement can belong to different files.
    const retained = (artifact: TaskArtifact) => task.deliverable.artifacts.some(
      file => file.id === artifact.id && file.sha256 === artifact.sha256,
    );
    const request = previewRequest.current;
    if (request && !retained(request.artifact)) {
      request.controller.abort();
      previewRequest.current = null;
      setPreviewLoadingId(null);
    }
    if (preview && previewUrlRef.current === preview.url && !retained(preview.artifact)) {
      URL.revokeObjectURL(preview.url);
      previewUrlRef.current = null;
      setPreview(null);
    }
  }, [task.deliverable.artifacts, preview]);
  const openImagePreview = (artifact: TaskArtifact) => {
    const client = clientRef?.current ?? null;
    if (!client) {
      setPreviewError("Preview needs an active Hub session.");
      return;
    }
    if (preview?.id === artifact.id) {
      clearPreview();
      return;
    }
    previewRequest.current?.controller.abort();
    const controller = new AbortController();
    previewRequest.current = { controller, artifact };
    const current = () => previewRequest.current?.controller === controller && !controller.signal.aborted && clientRef?.current === client;
    setPreviewError(null);
    setPreviewLoadingId(artifact.id);
    void client
      .getTaskArtifact(task.id, artifact.id, controller.signal)
      .then(async (blob) => {
        if (!current()) return;
        if (blob.size !== artifact.sizeBytes) {
          setPreviewError(unavailableMessage(artifact.name));
          return;
        }
        if (artifact.sha256 && typeof crypto !== "undefined" && crypto.subtle && typeof blob.arrayBuffer === "function") {
          const bytes = await blob.arrayBuffer();
          if (!current()) return;
          const digest = await crypto.subtle.digest("SHA-256", bytes);
          if (!current()) return;
          const hex = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
          if (hex.toLowerCase() !== artifact.sha256.toLowerCase()) {
            setPreviewError(unavailableMessage(artifact.name));
            return;
          }
        }
        const url = URL.createObjectURL(blob);
        if (previewUrlRef.current) URL.revokeObjectURL(previewUrlRef.current);
        previewUrlRef.current = url;
        setPreview({ id: artifact.id, name: artifact.name, url, artifact });
      })
      .catch((cause: unknown) => {
        if (!current()) return;
        if (cause instanceof HubApiError && cause.status === 404) {
          setPreviewError(unavailableMessage(artifact.name));
          return;
        }
        setPreviewError(cause instanceof Error ? cause.message : "Could not load image preview.");
      })
      .finally(() => {
        if (!current()) return;
        previewRequest.current = null;
        setPreviewLoadingId(null);
      });
  };

  const markdown = result && hasResult(task) ? result.markdown : null;
  if (!markdown && !links.length && !totalArtifacts) {
    return (
      <p className="reading-empty" role="status">
        No deliverables yet.
      </p>
    );
  }
  return (
    <div className="bench-outputs">
      {markdown && result && (
        <DetailSection
          className="bench-result"
          title="Result"
          label="Task Result"
          actions={
            <>
              <time title={new Date(result.recordedAtMs).toLocaleString()}>
                {formatRelativeTime(result.recordedAtMs)}
              </time>
              <button className="bench-copy" onClick={() => onCopyText?.("Task Result", markdown)}>
                <Copy size={13} />
                Copy
              </button>
              {sections.length > 1 && <ResultSections headings={sections} />}
            </>
          }
        >
          <div ref={report} tabIndex={-1} className="task-result-body">
            <MarkdownText onCopyText={onCopyText} markdown={markdown} onSections={setSections} />
          </div>
        </DetailSection>
      )}
      {!!links.length && (
        <DetailSection title="Links">
          <ul className="output-links" aria-label="Deliverable links">
            {links.map((link) => (
              <li key={link.id} data-source-round={link.sourceRoundNumber}>
                <OutputLink link={link} />
                <IconButton
                  title="Copy URL"
                  label={`Copy URL for ${link.fullLabel}`}
                  onClick={() => onCopyText?.("URL", link.url)}
                >
                  <Copy size={13} />
                </IconButton>
              </li>
            ))}
          </ul>
        </DetailSection>
      )}
      {!!totalArtifacts && (
        <DetailSection title={`Artifacts (${totalArtifacts})`}>
          {(error || previewError) && (
            <div role="alert">
              {error ?? previewError}{" "}
              <button className="bench-copy" onClick={() => { dismissError(); setPreviewError(null); }}>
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
              const unavailable = isUnavailable(file);
              const source = file.sourceRoundNumber == null ? undefined : `Registered in Round ${file.sourceRoundNumber}`;
              const hint = unavailable ? `${file.name} is unavailable on the Hub · select to try again`
                : `Download ${file.name} · ${file.mediaType || ARTIFACT_KIND_LABELS[artifact.kind]}`;
              return (
                <li className="max-w-full flex items-center gap-1.5" key={file.id} data-source-round={file.sourceRoundNumber}>
                  <button
                    type="button"
                    className="bench-file"
                    disabled={downloadingId !== null}
                    data-unavailable={unavailable || undefined}
                    aria-label={`Download ${file.name}${unavailable ? " (unavailable)" : ""}`}
                    aria-description={source}
                    title={[hint, source].filter(Boolean).join(" · ")}
                    onClick={() => download(artifact)}
                  >
                    <Icon size={14} />
                    <span className="flex-1 truncate">{file.name}</span>
                    <small>{formatBytes(file.sizeBytes)}</small>
                    {unavailable ? <small>Unavailable</small> : <Download size={12} />}
                  </button>
                  {artifact.kind === "image" && !unavailable && (
                    <button
                      type="button"
                      className="task-section-link"
                      disabled={previewLoadingId === file.id}
                      aria-pressed={preview?.id === file.id}
                      aria-label={`Preview ${file.name}`}
                      onClick={() => openImagePreview(artifact)}
                    >
                      <Eye size={13} aria-hidden />
                      <span>{previewLoadingId === file.id ? "Loading…" : preview?.id === file.id ? "Hide" : "Preview"}</span>
                    </button>
                  )}
                  {matchesReport && (
                    <button type="button" className="task-section-link" aria-label={`View result for ${file.name}`}
                      onClick={() => {
                        report.current?.focus({ preventScroll: true });
                        report.current?.scrollIntoView({ block: "start" });
                      }}>
                      View result
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
          {preview && (
            <figure className="mt-3 rounded-[var(--radius-md)] border border-[var(--border-subtle)] bg-[var(--bg-well)] p-3">
              <figcaption className="mb-2 flex items-center justify-between gap-2 text-[length:var(--type-fact)]">
                <span className="truncate font-medium">{preview.name}</span>
                <span className="flex items-center gap-2">
                  <button type="button" className="bench-copy" onClick={() => download(preview.artifact)}>
                    <Download size={12} aria-hidden /> Download
                  </button>
                  <button type="button" className="bench-copy" aria-label="Close image preview" onClick={clearPreview}>
                    <X size={12} aria-hidden /> Close
                  </button>
                </span>
              </figcaption>
              <img
                src={preview.url}
                alt={preview.name}
                className="max-h-[420px] max-w-full rounded-[var(--radius-sm)] border border-[var(--border-subtle)] object-contain"
              />
            </figure>
          )}
        </DetailSection>
      )}
    </div>
  );
}
