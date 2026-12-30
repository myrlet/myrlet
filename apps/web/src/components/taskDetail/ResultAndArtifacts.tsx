import { IconButton } from "../../shared/ui/Button";
import { useLayoutEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { Copy, Download, Eye, File, FileCode2, FileImage, FileText } from "lucide-react";
import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import type { ArtifactMetadata, TaskRecord } from "../../api/types";
import { formatRelativeTime } from "../../format";

import { DetailSection } from "./DetailSection";
import { artifactPreview, formatBytes, matchesMetadata, projectArtifact, unavailableMessage } from "./artifacts";
import { ArtifactPreviewModal } from "./ArtifactPreviewModal";
import type { ArtifactKind, ArtifactPreview, TaskArtifact } from "./artifacts";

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

type FileError = { artifact: TaskArtifact; message: string };

function sameFile(a: ArtifactMetadata, b: ArtifactMetadata) {
  return a.id === b.id && a.sha256 === b.sha256 && a.sizeBytes === b.sizeBytes &&
    a.name === b.name && a.mediaType === b.mediaType;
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
        const matches = await matchesMetadata(blob, artifact, controller.signal, "download");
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
  const session = clientRef?.current;
  const [preview, setPreview] = useState<{
    taskId: string;
    session: typeof session;
    artifact: TaskArtifact;
    format: ArtifactPreview;
    trigger: HTMLButtonElement;
  } | null>(null);
  const current = preview && preview.taskId === task.id && preview.session === session &&
    task.deliverable.artifacts.some(file => sameFile(file, preview.artifact));
  useLayoutEffect(() => {
    if (preview && !current) setPreview(null);
  }, [preview, current]);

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
              const format = artifactPreview(artifact);
              const matchesReport = !!markdown && artifact.kind === "markdown" && !!file.sha256 && file.sha256 === result?.sha256;
              const unavailable = isUnavailable(file);
              const downloading = downloadingId === file.id;
              const failure = error && sameFile(error.artifact, file) ? error : null;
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
                  {format && (!unavailable || preview?.artifact.id === file.id) && (
                    <button type="button" className="task-section-link" aria-haspopup="dialog"
                      aria-label={`Preview ${file.name}`} onClick={event => setPreview({
                        taskId: task.id, session, artifact, format, trigger: event.currentTarget,
                      })}>
                      <span className="control-content"><Eye size={14} aria-hidden />Preview</span>
                    </button>
                  )}
                  {matchesReport && (
                    <button type="button" className="task-section-link artifact-result-link" aria-label={`View result for ${file.name}`}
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
                      <button className="bench-copy" onClick={dismissError}>Dismiss</button>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        </DetailSection>
      )}
      {preview && current && (
        <ArtifactPreviewModal {...preview} clientRef={clientRef} onClose={() => setPreview(null)}
          onDownload={() => download(preview.artifact)} downloadingId={downloadingId}
          downloadError={error && sameFile(error.artifact, preview.artifact) ? error.message : null} />
      )}
      {markdown && result && (
        <DetailSection
          className="bench-result"
          title="Task Result"
          actions={
            <>
              <time className="tabular" title={new Date(result.recordedAtMs).toLocaleString()}>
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
    </div>
  );
}
