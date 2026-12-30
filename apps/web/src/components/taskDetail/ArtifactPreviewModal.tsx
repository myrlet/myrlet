import "./artifact-preview.css";
import { Download, X } from "lucide-react";
import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { HubClient } from "../../api/client";
import { HubApiError } from "../../api/http";
import { Button, IconButton } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import { formatBytes, matchesMetadata, unavailableMessage, type ArtifactPreview, type TaskArtifact } from "./artifacts";
import { MarkdownText } from "./MarkdownText";

interface PreviewSource {
  taskId: string;
  session: HubClient | null | undefined;
  clientRef?: RefObject<HubClient | null>;
  artifact: TaskArtifact;
  format: ArtifactPreview;
}

type Content = { error: string } | { url: string } | { text: string };

/** One modal owns one immutable file. Neither pending bytes nor URLs outlive it. */
function usePreview({ taskId, session, clientRef, artifact, format }: PreviewSource) {
  const [content, setContent] = useState<Content | null>(null);
  useLayoutEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    const current = () => !signal.aborted && clientRef?.current === session;
    let url: string | undefined;
    async function load(): Promise<Content | null> {
      if (artifact.sizeBytes > format.limit) return { error: "File too large to preview. Download it instead." };
      if (!session) return { error: "Preview needs an active Hub session." };
      if (!Number.isSafeInteger(artifact.sizeBytes) || artifact.sizeBytes < 0 || !artifact.sha256 || !globalThis.crypto?.subtle) {
        return { error: "Integrity checks unavailable. Cannot preview this file." };
      }
      const blob = await session.getTaskArtifact(taskId, artifact.id, signal);
      if (!current()) return null;
      if (!await matchesMetadata(blob, artifact, signal, "preview")) {
        return { error: "File size or SHA-256 mismatch. Preview blocked." };
      }
      if (!current()) return null;
      if (blob.size === 0) return { text: "" };
      if (format.kind === "image") {
        // The Hub always sends an attachment, never an image/document response.
        url = URL.createObjectURL(blob.slice(0, blob.size, format.mime));
        return { url };
      }
      return { text: await blob.text() };
    }
    void load().then(value => {
      if (current()) setContent(value);
    }).catch((error: unknown) => {
      if (!current()) return;
      setContent({ error: error instanceof HubApiError && error.status === 404
        ? unavailableMessage(artifact.name) : "Could not load preview. Try downloading the file." });
    });
    return () => {
      controller.abort();
      if (url) URL.revokeObjectURL(url);
    };
  }, [taskId, session, clientRef, artifact, format]);
  return content;
}

// Apply restrictions before any author markup. These cannot relax an inherited
// script-src policy. Only a focused preview can request its own dismissal.
const sandboxHead = `<!doctype html><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; base-uri 'none'; form-action 'none'; connect-src 'none'; frame-src 'none'; object-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; media-src data:">
<meta name="referrer" content="no-referrer"><meta name="color-scheme" content="light dark">
<script>
addEventListener('keydown', e => {
  if (e.key === 'Escape' && !e.isComposing) parent.postMessage('artifact:escape', '*');
}, true);
parent.postMessage('artifact:ready', '*');
</script>`;

function HtmlPreview({ text, name, onClose }: { text: string; name: string; onClose: () => void }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [ready, setReady] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const isStatic = loaded && !ready;
  // An inherited script-src can block the Escape listener inside srcdoc.
  // Keep focus in the parent while still allowing the static document to scroll.
  useLayoutEffect(() => {
    if (!isStatic) return;
    const node = frame.current;
    let pending = 0;
    function restore() {
      cancelAnimationFrame(pending);
      pending = requestAnimationFrame(() => {
        if (node && document.activeElement === node) node.closest<HTMLElement>("[role=dialog]")?.focus({ preventScroll: true });
      });
    }
    restore();
    window.addEventListener("blur", restore);
    return () => {
      cancelAnimationFrame(pending);
      window.removeEventListener("blur", restore);
    };
  }, [isStatic]);
  useLayoutEffect(() => {
    function receive(event: MessageEvent) {
      if (event.origin !== "null" || !frame.current?.contentWindow || event.source !== frame.current.contentWindow) return;
      if (event.data === "artifact:ready") setReady(true);
      if (event.data === "artifact:escape" && document.activeElement === frame.current) onClose();
    }
    window.addEventListener("message", receive);
    return () => window.removeEventListener("message", receive);
  }, [onClose]);
  return <>
    <p className="artifact-sandbox-note">Sandboxed preview · single-file HTML{isStatic && " · Scripts unavailable"}</p>
    <iframe ref={frame} tabIndex={isStatic ? -1 : undefined} title={`Sandboxed preview of ${name}`} sandbox="allow-scripts" referrerPolicy="no-referrer"
      {...{ credentialless: true }} srcDoc={sandboxHead + text} onLoad={() => setLoaded(true)} />
  </>;
}

interface Props extends PreviewSource {
  trigger: HTMLButtonElement;
  onClose: () => void;
  onDownload: () => void;
  downloadingId: string | null;
  downloadError: string | null;
}

export function ArtifactPreviewModal(props: Props) {
  const { artifact, format, trigger, onClose, onDownload, downloadingId, downloadError } = props;
  const close = useRef<HTMLButtonElement>(null);
  const content = usePreview(props);
  const [brokenImage, setBrokenImage] = useState(false);
  const mime = artifact.mediaType?.trim() || format.mime;
  function body() {
    if (!content) return <p role="status">Loading preview…</p>;
    if ("error" in content) return <p role="alert">{content.error}</p>;
    if ("url" in content) return brokenImage ? <p role="alert">Could not display this image.</p> : (
      <div className="artifact-image">
        <img src={content.url} alt={artifact.name} draggable={false} onError={() => setBrokenImage(true)} />
      </div>
    );
    if (!content.text) return <p role="status">This file is empty.</p>;
    if (format.kind === "html") return <HtmlPreview text={content.text} name={artifact.name} onClose={onClose} />;
    if (format.kind === "markdown") return (
      <div className="artifact-document" tabIndex={0}><MarkdownText markdown={content.text} /></div>
    );
    return <pre className="artifact-document" tabIndex={0}><code>{content.text}</code></pre>;
  }
  return (
    <Dialog nestedBackdrop label={`Preview ${artifact.name}`} className="dialog-panel artifact-preview" onClose={onClose}
      initialFocus={close} resolveFinalFocus={() => trigger}>
      <header className="dialog-header">
        <div className="dialog-heading">
          <h2 className="dialog-title truncate" title={artifact.name}>{artifact.name}</h2>
          <div className="artifact-meta"><span>{formatBytes(artifact.sizeBytes)}</span><span aria-hidden>·</span>
            <span className="truncate" title={mime}>{mime}</span>
          </div>
        </div>
        <Button size="sm" onClick={onDownload} disabled={downloadingId !== null} aria-busy={downloadingId === artifact.id}>
          <Download size={14} aria-hidden />{downloadingId === artifact.id ? "Downloading…" : "Download"}
        </Button>
        <IconButton ref={close} label="Close preview" title="Close preview (Esc)" onClick={onClose}>
          <X size={16} aria-hidden />
        </IconButton>
      </header>
      {downloadError && <div className="artifact-download-error" role="alert">{downloadError}</div>}
      {body()}
    </Dialog>
  );
}
