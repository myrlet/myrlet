/**
 * Safe, bounded preview of one confirmed Task Artifact.
 *
 * Bytes arrive through the same-origin, authorized `getTaskArtifact` route and
 * are decoded as plain text with a hard size cap. Markdown renders through the
 * HTML-disabled reader; code, JSON, and plain text render inside `<pre>` so the
 * browser can never execute uploaded HTML or script. Images, archives, and any
 * unrecognized kind fall back to file metadata plus a download action.
 */

import { Suspense, lazy, useEffect, useState } from "react";
import type { RefObject } from "react";
import { RotateCcw } from "lucide-react";

import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import {
  ARTIFACT_PREVIEW_MAX_BYTES,
  isPreviewableKind,
} from "./artifacts";
import type { TaskArtifact } from "./artifacts";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

type PreviewState =
  | { readonly status: "loading" }
  | { readonly status: "ready"; readonly text: string }
  | { readonly status: "error"; readonly message: string }
  | { readonly status: "tooLarge" }
  | { readonly status: "unavailable" };

export interface ArtifactPreviewRendererProps {
  readonly taskId: string;
  readonly artifact: TaskArtifact;
  readonly clientRef?: RefObject<HubClient | null>;
  readonly onDownload?: (artifact: TaskArtifact) => void;
}

function formatPreviewBudget(): string {
  return `${Math.floor(ARTIFACT_PREVIEW_MAX_BYTES / 1024)} KiB`;
}

/**
 * Read a Blob as text without depending on `Blob.text`, which jsdom does not
 * implement. `FileReader` reads asynchronously and is available in every
 * browser this UI targets.
 */
function readBlobText(blob: Blob): Promise<string> {
  if (typeof blob.text === "function") return blob.text();
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.onerror = () => reject(reader.error ?? new Error("The Artifact could not be decoded."));
    reader.readAsText(blob);
  });
}

function prettyJson(text: string): string {
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return text;
  }
}

export function ArtifactPreviewRenderer({
  taskId,
  artifact,
  clientRef,
  onDownload,
}: ArtifactPreviewRendererProps) {
  const [retryToken, setRetryToken] = useState(0);
  const [state, setState] = useState<PreviewState>({ status: "loading" });
  const previewable = isPreviewableKind(artifact.kind);

  useEffect(() => {
    if (!previewable) return;
    if (artifact.sizeBytes > ARTIFACT_PREVIEW_MAX_BYTES) {
      setState({ status: "tooLarge" });
      return;
    }
    const client = clientRef?.current;
    if (client === null || client === undefined) {
      setState({ status: "unavailable" });
      return;
    }
    let cancelled = false;
    const controller = new AbortController();
    setState({ status: "loading" });
    void client
      .getTaskArtifact(taskId, artifact.id, controller.signal)
      .then(async (blob) => {
        if (cancelled) return;
        if (blob.size > ARTIFACT_PREVIEW_MAX_BYTES) {
          setState({ status: "tooLarge" });
          return;
        }
        const text = await readBlobText(blob);
        if (!cancelled) setState({ status: "ready", text });
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setState({
          status: "error",
          message:
            error instanceof HubApiError && error.status === 404
              ? "These Artifact bytes are no longer available."
              : error instanceof Error
                ? error.message
                : "The Artifact could not be read.",
        });
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [artifact.id, artifact.sizeBytes, clientRef, previewable, retryToken, taskId]);

  if (!previewable) {
    return (
      <div className="artifact-preview artifact-preview-fallback">
        <p className="artifact-preview-note">
          {artifact.kind === "image"
            ? "Images are shown as metadata only; Myrlet never renders uploaded content inline."
            : "Preview is not available for this file type."}
        </p>
        <dl className="artifact-preview-meta">
          <div>
            <dt>Media type</dt>
            <dd className="mono">{artifact.mediaType ?? "Not reported"}</dd>
          </div>
          <div>
            <dt>Size</dt>
            <dd className="tabular">{artifact.sizeBytes} bytes</dd>
          </div>
          <div>
            <dt>SHA-256</dt>
            <dd className="mono" title={artifact.sha256}>
              {artifact.sha256.slice(0, 16)}…
            </dd>
          </div>
        </dl>
        {onDownload === undefined ? null : (
          <button
            type="button"
            className="task-section-link"
            onClick={() => onDownload(artifact)}
          >
            Download file
          </button>
        )}
      </div>
    );
  }

  if (state.status === "loading") {
    return (
      <div className="artifact-preview" role="status">
        <p className="artifact-preview-note">Loading preview…</p>
      </div>
    );
  }

  if (state.status === "tooLarge") {
    return (
      <div className="artifact-preview artifact-preview-fallback">
        <p className="artifact-preview-note">
          Preview is limited to {formatPreviewBudget()}; download the file to
          inspect it.
        </p>
        {onDownload === undefined ? null : (
          <button
            type="button"
            className="task-section-link"
            onClick={() => onDownload(artifact)}
          >
            Download file
          </button>
        )}
      </div>
    );
  }

  if (state.status === "unavailable") {
    return (
      <div className="artifact-preview artifact-preview-fallback">
        <p className="artifact-preview-note">
          Preview needs an active Hub session; download the file instead.
        </p>
      </div>
    );
  }

  if (state.status === "error") {
    return (
      <div className="artifact-preview artifact-preview-fallback" role="status">
        <p className="artifact-preview-note">{state.message}</p>
        <button
          type="button"
          className="task-section-link"
          onClick={() => setRetryToken((token) => token + 1)}
        >
          <RotateCcw size={12} aria-hidden="true" />
          Retry preview
        </button>
      </div>
    );
  }

  if (state.text.trim() === "") {
    return (
      <div className="artifact-preview artifact-preview-fallback">
        <p className="artifact-preview-note">The Artifact is empty.</p>
      </div>
    );
  }

  if (artifact.kind === "markdown") {
    return (
      <div className="artifact-preview artifact-preview-markdown">
        <Suspense
          fallback={<pre className="artifact-preview-text">{state.text}</pre>}
        >
          <ResultMarkdown markdown={state.text} />
        </Suspense>
      </div>
    );
  }

  return (
    <div className="artifact-preview">
      <pre className="artifact-preview-text">
        <code>{artifact.extension === "json" ? prettyJson(state.text) : state.text}</code>
      </pre>
    </div>
  );
}
