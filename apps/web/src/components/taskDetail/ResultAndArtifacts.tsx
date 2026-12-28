import { IconButton } from "../../shared/ui/Button";
import { useLayoutEffect, useRef, useState } from "react";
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

type FileError = { artifact: TaskArtifact; message: string };

function sameFile(a: ArtifactMetadata, b: ArtifactMetadata) {
  return a.id === b.id && a.sha256 === b.sha256;
}

async function matchesMetadata(blob: Blob, artifact: ArtifactMetadata, signal: AbortSignal) {
  if (blob.size !== artifact.sizeBytes) return false;
  if (!artifact.sha256 || !globalThis.crypto?.subtle || typeof blob.arrayBuffer !== "function") return true;
  const bytes = await blob.arrayBuffer();
  if (signal.aborted) return false;
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  const hex = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
  return hex === artifact.sha256.toLowerCase();
}

/**
 * Listed metadata does not guarantee a download: the Hub keeps confirmed metadata when the
 * stored file is missing or fails verification and answers `404` for the bytes. Such an
 * Artifact stays listed, marked unavailable; selecting it again retries the read.
 */
function useArtifactDownload(task: TaskRecord, clientRef: RefObject<HubClient | null> | undefined) {
  const taskId = task.id;
  const request = useRef<{ controller: AbortController; artifact: TaskArtifact } | null>(null);
  const session = clientRef?.current;
  useLayoutEffect(() => {
    setError(null);
    setDownloadingId(null);
    setUnavailable(new Set());
    return () => {
      request.current?.controller.abort();
      request.current = null;
    };
  }, [taskId, session]);
  useLayoutEffect(() => {
    const pending = request.current;
    if (pending && !task.deliverable.artifacts.some(file => sameFile(file, pending.artifact))) {
      pending.controller.abort();
      request.current = null;
      setDownloadingId(null);
    }
  }, [task.deliverable.artifacts]);
  const [downloadingId, setDownloadingId] = useState<string | null>(null);
  const [error, setError] = useState<FileError | null>(null);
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
    const fail = (message: string) => setError({ artifact, message });
    const client = clientRef?.current ?? null;
    if (client === null) {
      fail("Download needs an active Hub session.");
      return;
    }
    if (request.current) return;
    setError(null);
    const controller = new AbortController();
    request.current = { controller, artifact };
    const current = () => !controller.signal.aborted && clientRef?.current === client;
    setDownloadingId(artifact.id);
    void client
      .getTaskArtifact(taskId, artifact.id, controller.signal)
      .then(async (blob) => {
        if (!current()) return;
        const matches = await matchesMetadata(blob, artifact, controller.signal);
        if (!current()) return;
        if (!matches) {
          mark(artifact, true);
          fail(unavailableMessage(artifact.name));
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
          fail(unavailableMessage(artifact.name));
          return;
        }
        fail(cause instanceof Error ? cause.message : "The Artifact could not be downloaded.");
      })
      .finally(() => {
        if (request.current?.controller !== controller) return;
        request.current = null;
        setDownloadingId(null);
      });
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
  const { download, downloadingId, error, dismissError, isUnavailable } = useArtifactDownload(task, clientRef);
  const [preview, setPreview] = useState<{
    readonly trigger: HTMLButtonElement;
    readonly url: string;
    readonly artifact: TaskArtifact;
  } | null>(null);
  const [previewLoadingId, setPreviewLoadingId] = useState<string | null>(null);
  const [previewError, setPreviewError] = useState<FileError | null>(null);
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
      file => sameFile(file, artifact),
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
  const openImagePreview = (artifact: TaskArtifact, trigger: HTMLButtonElement) => {
    const fail = (message: string) => setPreviewError({ artifact, message });
    if (previewRequest.current?.artifact.id === artifact.id) return;
    const client = clientRef?.current ?? null;
    if (!client) {
      fail("Preview needs an active Hub session.");
      return;
    }
    if (preview?.artifact.id === artifact.id) {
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
        const matches = await matchesMetadata(blob, artifact, controller.signal);
        if (!current()) return;
        if (!matches) {
          fail(unavailableMessage(artifact.name));
          return;
        }
        const url = URL.createObjectURL(blob);
        if (previewUrlRef.current) URL.revokeObjectURL(previewUrlRef.current);
        previewUrlRef.current = url;
        setPreview({ trigger, url, artifact });
      })
      .catch((cause: unknown) => {
        if (!current()) return;
        if (cause instanceof HubApiError && cause.status === 404) {
          fail(unavailableMessage(artifact.name));
          return;
        }
        fail(cause instanceof Error ? cause.message : "Could not load image preview.");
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
              <button className="bench-copy" disabled={!onCopyText} onClick={() => onCopyText?.("Task Result", markdown)}>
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
                  title="Copy URL" disabled={!onCopyText}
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
          <ul className="output-files" aria-label="Artifacts">
            {[...imageArtifacts, ...documentArtifacts].map((file) => {
              const artifact = projectArtifact(file);
              const Icon = file.mediaType === "application/pdf" ? FileText : ARTIFACT_ICONS[artifact.kind];
              // The Hub Result is renderable Markdown. Artifact bytes stay download-only.
              const matchesReport = !!markdown && artifact.kind === "markdown" && !!file.sha256 && file.sha256 === result?.sha256;
              const unavailable = isUnavailable(file);
              const downloading = downloadingId === file.id;
              const showing = preview?.artifact.id === file.id;
              const failure = [error, previewError].find(issue => issue && sameFile(issue.artifact, file));
              const suffix = file.name.match(/\.[a-z0-9]{1,10}$/i)?.[0] ?? "";
              const source = file.sourceRoundNumber == null ? undefined : `Registered in Round ${file.sourceRoundNumber}`;
              const hint = unavailable ? `${file.name} is unavailable on the Hub · select to try again`
                : `Download ${file.name} · ${file.mediaType || ARTIFACT_KIND_LABELS[artifact.kind]}`;
              return (
                <li key={file.id} data-source-round={file.sourceRoundNumber}>
                  <button
                    type="button"
                    className="bench-file"
                    aria-disabled={downloadingId !== null || undefined}
                    aria-busy={downloading || undefined}
                    data-unavailable={unavailable || undefined}
                    aria-label={`Download ${file.name}${unavailable ? " (unavailable)" : ""}`}
                    aria-description={source}
                    title={[hint, source].filter(Boolean).join(" · ")}
                    onClick={() => download(artifact)}
                  >
                    <Icon size={14} />
                    <span className="bench-filename"><span className="truncate">{file.name.slice(0, file.name.length - suffix.length)}</span>{suffix}</span>
                    <small>{downloading ? "Downloading…" : formatBytes(file.sizeBytes)}</small>
                    {unavailable ? <small>Unavailable</small> : <Download size={12} />}
                  </button>
                  {artifact.kind === "image" && (!unavailable || showing) && (
                    <button
                      type="button"
                      className="task-section-link"
                      aria-disabled={previewLoadingId === file.id || undefined}
                      aria-busy={previewLoadingId === file.id || undefined}
                      aria-pressed={showing}
                      aria-label={`Preview ${file.name}`}
                      onClick={event => openImagePreview(artifact, event.currentTarget)}
                    >
                      <Eye size={13} aria-hidden />
                      <span>{previewLoadingId === file.id ? "Loading…" : showing ? "Hide" : "Preview"}</span>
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
                  {failure && (
                    <div className="alert alert-error" role="alert">
                      {failure.message}
                      <button className="bench-copy" onClick={() => failure === error ? dismissError() : setPreviewError(null)}>Dismiss</button>
                    </div>
                  )}
                  {showing && (
                    <figure className="artifact-preview">
                      <figcaption>
                        <span className="truncate font-medium" title={file.name}>{file.name}</span>
                        <button type="button" className="bench-copy" disabled={downloadingId !== null} onClick={() => download(artifact)}>
                          <Download size={12} aria-hidden /> Download
                        </button>
                        <button type="button" className="bench-copy" aria-label="Close image preview" onClick={() => {
                          clearPreview();
                          preview.trigger.focus();
                        }}>
                          <X size={12} aria-hidden /> Close
                        </button>
                      </figcaption>
                      <img src={preview.url} alt={file.name} onLoad={event => {
                        if (document.activeElement === preview.trigger) event.currentTarget.closest("li")?.scrollIntoView?.({ block: "nearest" });
                      }} />
                    </figure>
                  )}
                </li>
              );
            })}
          </ul>
        </DetailSection>
      )}
    </div>
  );
}
