import { Button } from "../../shared/ui/Button";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { CreateEnrollmentCodeRequest, CreateEnrollmentCodeResponse } from "../../api/types";
import { buildPairCommand, formatTimestamp } from "../../format";
import { describeIssueError } from "../../api/errors";

export interface PairingCardProps {
  readonly baseUrl: string;
  readonly issued: CreateEnrollmentCodeResponse | null;
  readonly busy: boolean;
  readonly onCreateEnrollmentCode: (request: CreateEnrollmentCodeRequest) => Promise<void>;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onClose: () => void;
}

/**
 * One-step pairing: an inline panel inside WorkersWorkbench that issues a
 * single-use enrollment code and shows the copy-ready `myrlet pair` command
 * once. Escape closes this panel and returns focus to its opener without
 * dismissing the outer Workers workbench.
 */
export function PairingCard({ baseUrl, issued, busy, onCreateEnrollmentCode, onCopyText, onClose }: PairingCardProps) {
  const lifetimeRef = useRef<HTMLInputElement>(null);
  const copyRef = useRef<HTMLButtonElement>(null);
  const openerRef = useRef<HTMLElement | null>(
    typeof document !== "undefined" && document.activeElement instanceof HTMLElement ? document.activeElement : null,
  );
  const [lifetime, setLifetime] = useState("600");
  const [suggestedId, setSuggestedId] = useState("");
  const [autoApprove, setAutoApprove] = useState(false);
  const [error, setError] = useState("");
  const [now, setNow] = useState(Date.now);
  const seenCode = useRef(false);
  useEffect(() => {
    const opener = openerRef.current;
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      onClose();
    };
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
      if (opener?.isConnected) {
        queueMicrotask(() => {
          if (opener.isConnected) opener.focus({ preventScroll: true });
        });
      }
    };
  }, [onClose]);
  useEffect(() => {
    if (!issued) return;
    seenCode.current = true;
    const expiresAtMs = issued.expiresAtMs;
    let timer: number | undefined;
    const tick = (): void => {
      const current = Date.now();
      setNow(current);
      /* The code is dead once this fires; stop counting instead of leaving a
         forever interval behind while the panel stays open. */
      if (current >= expiresAtMs) window.clearInterval(timer);
    };
    tick();
    if (Date.now() < expiresAtMs) timer = window.setInterval(tick, 250);
    return () => window.clearInterval(timer);
  }, [issued]);
  const seconds = issued ? Math.max(0, Math.ceil((issued.expiresAtMs - now) / 1000)) : 0;
  const command = issued && buildPairCommand(baseUrl);
  const showCode = Boolean(command && seconds > 0);
  useLayoutEffect(() => {
    const control = showCode ? copyRef : lifetimeRef;
    control.current?.focus();
  }, [showCode]);
  return <section role="region" aria-label="Pair a Worker" className="worker-pair-panel">
    <div className="pairing-card">
      <header className="pair-dialog-heading"><h2 id="pair-dialog-title" className="pairing-title">Pair a Worker</h2></header>
      {issued && command && showCode ? <div className="pairing-result">
        <span className="field-label">Pairing code</span>
        <div className="pairing-code-line">
          <strong className="pair-code">{issued.enrollmentCode}</strong>
          <Button size="sm" onClick={() => onCopyText("pairing code", issued.enrollmentCode)}>Copy code</Button>
          {issued.autoApprove ? <span className="hub-pill hub-pill-accent">Auto-approve</span> : null}
          <span className="field-hint" title={formatTimestamp(issued.expiresAtMs)}>Expires in {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")}</span>
        </div>
        <span className="field-label">Enrollment command</span>
        <div className="terminal-bar"><code className="terminal-command">{command}</code>
          <Button ref={copyRef} size="sm" onClick={() => onCopyText("enrollment command", command)}>Copy command</Button></div>
        <div className="pairing-action">
          <Button size="sm" onClick={onClose}>Done</Button>
        </div>
      </div> : <form className="pairing-controls" noValidate onSubmit={async e => {
        e.preventDefault(); if (busy) return;
        const ttlSeconds = Number(lifetime);
        if (!Number.isSafeInteger(ttlSeconds) || ttlSeconds < 1) { setError("Enter a positive whole number of seconds."); return; }
        setError("");
        try {
          await onCreateEnrollmentCode({
            ttlSeconds,
            suggestedWorkerId: suggestedId.trim() || null,
            ...(autoApprove ? { autoApprove: true } : {}),
          });
        }
        catch (reason) { setError(describeIssueError(reason)); }
      }}>
        {seenCode.current && <p className="pairing-description">The previous code expired. Generate another to pair this host.</p>}
        <label className="field">
          <span className="field-label">Code lifetime (seconds)</span>
          <div className="flex flex-wrap items-center gap-2">
            <input ref={lifetimeRef} type="number" step="1" className="input input-mono" value={lifetime} onChange={e=>setLifetime(e.target.value)} disabled={busy}/>
            <div className="flex items-center gap-1" role="group" aria-label="Lifetime presets">
              {([["10m", "600"], ["30m", "1800"], ["1h", "3600"]] as const).map(([label, secs]) => (
                <Button key={secs} size="sm" variant={lifetime === secs ? "primary" : "ghost"} disabled={busy} onClick={() => setLifetime(secs)}>{label}</Button>
              ))}
            </div>
          </div>
        </label>
        <label className="field"><span className="field-label">Suggested Worker ID (optional)</span><input placeholder="ABCDEFGHJKMNPQRT" className="input input-mono" value={suggestedId} onChange={e=>setSuggestedId(e.target.value)} disabled={busy}/></label>
        <label className="flex items-center gap-2 text-sm cursor-pointer">
          <input
            type="checkbox"
            checked={autoApprove}
            onChange={(e) => setAutoApprove(e.target.checked)}
            disabled={busy}
          />
          <span>Auto-approve this Worker</span>
        </label>
        {error && <p role="alert" className="alert alert-error">{error}</p>}
        <div className="pairing-action"><Button variant="ghost" disabled={busy} onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" disabled={busy}>{busy ? "Generating…" : "Generate Pairing Code"}</Button></div>
      </form>}
    </div>
  </section>;
}
