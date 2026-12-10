import { X } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { CreateEnrollmentCodeRequest, CreateEnrollmentCodeResponse } from "../../api/types";
import { buildPairCommand, formatTimestamp } from "../../format";
import { describeIssueError } from "../../api/errors";
import { useEscapeLayer } from "../../state/useEscapeLayer";

export interface PairingCardProps {
  readonly baseUrl: string;
  readonly issued: CreateEnrollmentCodeResponse | null;
  readonly busy: boolean;
  readonly onCreateEnrollmentCode: (request: CreateEnrollmentCodeRequest) => Promise<void>;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onClose: () => void;
}

/**
 * One-step pairing: a native modal `<dialog>` that issues a single-use
 * enrollment code and shows the copy-ready `worker pair` command once.
 * The issued code is session state owned above, so the form locks while it is
 * live; the card owns only the lifetime and suggested-ID inputs.
 */
export function PairingCard({ baseUrl, issued, busy, onCreateEnrollmentCode, onCopyText, onClose }: PairingCardProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const lifetimeRef = useRef<HTMLInputElement>(null);
  const copyRef = useRef<HTMLButtonElement>(null);
  const [lifetime, setLifetime] = useState("600");
  const [suggestedId, setSuggestedId] = useState("");
  const [error, setError] = useState("");
  const [now, setNow] = useState(Date.now);
  const seenCode = useRef(false);
  useEscapeLayer(true, onClose);
  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    const opener = document.activeElement;
    if (typeof dialog.showModal === "function") dialog.showModal();
    else dialog.setAttribute("open", "");
    return () => {
      if (typeof dialog.close === "function" && dialog.open) dialog.close();
      else dialog.removeAttribute("open");
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, []);
  useEffect(() => {
    if (!issued) return;
    seenCode.current = true;
    const expiresAtMs = issued.expiresAtMs;
    let timer: number | undefined;
    const tick = (): void => {
      const current = Date.now();
      setNow(current);
      /* The code is dead once this fires; stop counting instead of leaving a
         forever interval behind while the dialog stays open. */
      if (current >= expiresAtMs) window.clearInterval(timer);
    };
    tick();
    if (Date.now() < expiresAtMs) timer = window.setInterval(tick, 250);
    return () => window.clearInterval(timer);
  }, [issued]);
  const seconds = issued ? Math.max(0, Math.ceil((issued.expiresAtMs - now) / 1000)) : 0;
  const command = issued && buildPairCommand(baseUrl, issued.enrollmentCode);
  const showCode = Boolean(command && seconds > 0);
  useLayoutEffect(() => {
    const control = showCode ? copyRef : lifetimeRef;
    control.current?.focus();
  }, [showCode]);
  return <dialog ref={dialogRef} id="worker-pairing" className="worker-pair-dialog" aria-labelledby="pair-dialog-title"
    onCancel={e => { e.preventDefault(); onClose(); }} onKeyDown={e => {
      e.stopPropagation();
      if (e.key === "Escape") { e.preventDefault(); onClose(); }
    }}
    onClick={e => { if (e.target === dialogRef.current) {
      const rect = dialogRef.current.getBoundingClientRect();
      if (e.clientX < rect.left || e.clientX > rect.right || e.clientY < rect.top || e.clientY > rect.bottom) onClose();
    } }}>
    <div className="pairing-card">
      <header className="pair-dialog-heading"><h2 id="pair-dialog-title" className="pairing-title">Pair a Worker</h2>
        <button type="button" className="icon-button" aria-label="Close pairing dialog" onClick={onClose}><X size={16}/></button></header>
      {issued && command && showCode ? <div className="pairing-result">
        <span className="field-label">Pairing code</span><div className="pairing-code-line"><strong className="pair-code">{issued.enrollmentCode}</strong>
        <span className="field-hint" title={formatTimestamp(issued.expiresAtMs)}>Expires in {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")}</span></div>
        <span className="field-label">Enrollment command</span><div className="terminal-bar"><code className="terminal-command">{command}</code>
          <button ref={copyRef} type="button" className="button button-sm" onClick={() => onCopyText("enrollment command", command)}>Copy command</button></div>
      </div> : <form className="pairing-controls" noValidate onSubmit={async e => {
        e.preventDefault(); if (busy) return;
        const ttlSeconds = Number(lifetime);
        if (!Number.isSafeInteger(ttlSeconds) || ttlSeconds < 1) { setError("Enter a positive whole number of seconds."); return; }
        setError("");
        try { await onCreateEnrollmentCode({ttlSeconds, suggestedWorkerId: suggestedId.trim() || null}); }
        catch (reason) { setError(describeIssueError(reason)); }
      }}>
        <p className="pairing-description">{seenCode.current ? "The previous code expired. Generate another to pair this host." : "Generate a single-use pairing code for a new host."}</p>
        <label className="field"><span className="field-label">Code lifetime (seconds)</span><input ref={lifetimeRef} type="number" step="1" className="input input-mono" value={lifetime} onChange={e=>setLifetime(e.target.value)} disabled={busy}/></label>
        <label className="field"><span className="field-label">Suggested Worker ID (optional)</span><input placeholder="ABCDEFGHJKMNPQRT" className="input input-mono" value={suggestedId} onChange={e=>setSuggestedId(e.target.value)} disabled={busy}/></label>
        {error && <p role="alert" className="alert alert-error">{error}</p>}
        <div className="pairing-action"><button type="button" className="button button-ghost" disabled={busy} onClick={onClose}>Cancel</button><button type="submit" className="button button-primary" disabled={busy}>{busy ? "Generating…" : "Generate Pairing Code"}</button></div>
      </form>}
    </div>
  </dialog>;
}
