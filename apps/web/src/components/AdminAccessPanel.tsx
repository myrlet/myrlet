/**
 * Admin access settings (a modal over the workspace).
 *
 * Issues new per-device Admin CLI credentials (the secret is shown once) and lists or
 * revokes issued credentials. The shared Web login credential never appears here: it is
 * not readable by page scripts, and only the Hub CLI can rotate it.
 */

import "./admin-access.css";
import { Button } from "../shared/ui/Button";
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { Check, Copy, Plus, ShieldCheck } from "lucide-react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import { describeHubError } from "../api/errors";
import type {
  AdminCredentialSummary,
  ApiCredentialTier,
  IssueAdminCredentialResponse,
} from "../api/types";
import { formatTimestamp } from "../format";
import { useCopyFeedback } from "../shared/hooks/useCopyFeedback";
import { SettingsDialog } from "../shared/ui/SettingsDialog";
import { SettingsListSkeleton } from "../shared/ui/Skeleton";
import { useInlineConfirmation } from "../shared/ui/useInlineConfirmation";

const MAX_LABEL_BYTES = 64;
const TIERS = ["admin", "owner", "readonly"] as const;
const TIER_HINT: Record<ApiCredentialTier, string> = {
  admin: "Full access, including system administration.",
  owner: "Task management and collaboration, without administration.",
  readonly: "Global observation only, without writes or admin-only reads.",
};

const encoder = new TextEncoder();
function utf8Bytes(text: string): number {
  return encoder.encode(text).length;
}

export interface AdminAccessPanelProps {
  readonly revision?: number;
  readonly open: boolean;
  readonly onClose: () => void;
  readonly client: HubClient | null;
  readonly baseUrl?: string;
  readonly canManage?: boolean;
  readonly onCopyText?: (label: string, text: string) => void;
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
}

interface AccessState {
  credentials: AdminCredentialSummary[];
  loading: boolean;
  error: string | null;
  denied?: boolean;
}

const EMPTY: AccessState = {
  credentials: [],
  loading: true,
  error: null,
};

export function AdminAccessPanel({
  revision,
  open,
  onClose,
  client,
  baseUrl,
  canManage = true,
  onCopyText,
  returnFocusRef,
}: AdminAccessPanelProps) {

  const labelErrorId = useId();
  const tierHintId = useId();
  const copyButton = useRef<HTMLButtonElement>(null);
  const issueButton = useRef<HTMLButtonElement>(null);
  const listHeading = useRef<HTMLHeadingElement>(null);
  const [state, setState] = useState<AccessState>(EMPTY);
  const [issued, setIssued] = useState<IssueAdminCredentialResponse | null>(null);
  const [tier, setTier] = useState<ApiCredentialTier>("admin");
  const [label, setLabel] = useState("");
  const leaveConfirmation = useInlineConfirmation<{ leave: () => void }>();
  const clearLeave = leaveConfirmation.close;
  const [busy, setBusy] = useState<string | null>(null);
  const { copied, flash } = useCopyFeedback();
  const loginCmdCopy = useCopyFeedback();
  const hubOrigin = (baseUrl && baseUrl.trim()) || (typeof window !== "undefined" ? window.location.origin : "");
  const loginCommand = hubOrigin ? `myrlet login --hub-url ${hubOrigin}` : "myrlet login";
  const trimmedLabel = label.trim();
  const labelBytes = utf8Bytes(trimmedLabel);
  const labelTooLong = labelBytes > MAX_LABEL_BYTES;
  const {
    value: confirmRevokeId,
    cancelRef: cancelRevokeRef,
    open: openRevokeConfirm,
    cancel: cancelRevokeConfirm,
    close: closeRevokeConfirm,
    onKeyDown: revokeConfirmKeyDown,
  } = useInlineConfirmation<string>(busy !== null);

  const writable = !!client && canManage && !state.denied;
  const writing = useRef<symbol | null>(null);
  const inFlight = useRef<{ client: HubClient; again: boolean } | null>(null);
  const reportFailure = useCallback((error: unknown, fallback: string) => {
    const denied = error instanceof HubApiError && (error.status === 401 || error.status === 403);
    if (denied) {
      // A list started before a rejected write must not restore access or rows.
      inFlight.current = null;
      writing.current = null;
      setBusy(null);
      setIssued(null);
      clearLeave();
    }
    setState(current => ({
      ...(denied ? { credentials: [], denied: true } : current),
      loading: false,
      error: describeHubError(error, fallback),
    }));
  }, [clearLeave]);

  const load = useCallback(async () => {
    if (!client) {
      return;
    }
    if (inFlight.current?.client === client) {
      inFlight.current.again = true;
      return;
    }
    const read = { client, again: false };
    inFlight.current = read;
    setState((current) => ({ ...current, loading: true, error: null }));
    do {
      read.again = false;
      try {
        const credentials = await client.listAdminCredentials();
        if (inFlight.current !== read) return;
        setState({ credentials: credentials.credentials, loading: false, error: null });
      } catch (error) {
        if (inFlight.current !== read) return;
        reportFailure(error, "Admin access could not be read.");
        if (inFlight.current !== read) return;
      }
    } while (read.again);
    inFlight.current = null;
  }, [client, reportFailure]);

  useLayoutEffect(() => {
    if (open) {
      setState(EMPTY);
      setBusy(null);
      closeRevokeConfirm();
      setIssued(null);
      setTier("admin");
      setLabel("");
      clearLeave();
      void load();
    }
    return () => { inFlight.current = null; writing.current = null; };
  }, [clearLeave, closeRevokeConfirm, open, load]);

  useEffect(() => {
    if (!writable) closeRevokeConfirm();
    else if (confirmRevokeId) cancelRevokeRef.current?.parentElement?.scrollIntoView?.({ block: "nearest" });
  }, [writable, confirmRevokeId, cancelRevokeRef, closeRevokeConfirm]);

  useEffect(() => {
    if (issued) copyButton.current?.focus();
  }, [issued]);

  const lastRevision = useRef(revision);
  useEffect(() => {
    if (open && lastRevision.current !== revision) void load();
    lastRevision.current = revision;
  }, [open, load, revision]);

  if (!open) {
    return null;
  }

  const issueDisabled = !writable || state.loading || busy !== null || issued !== null || labelTooLong;
  const issue = async (): Promise<void> => {
    if (!client || writing.current || issueDisabled) {
      return;
    }
    closeRevokeConfirm();
    const operation = Symbol();
    writing.current = operation;
    setBusy("issue");
    try {
      const request = trimmedLabel ? { tier, label: trimmedLabel } : { tier };
      const response = await client.issueAdminCredential(request);
      if (writing.current !== operation) return;
      setIssued(response);
      setLabel("");
      void load();
    } catch (error) {
      if (writing.current !== operation) return;
      reportFailure(error, "The CLI/API credential could not be issued.");
    } finally {
      if (writing.current === operation) {
        writing.current = null;
        setBusy(null);
      }
    }
  };

  const revoke = async (credentialId: string): Promise<void> => {
    if (!client || !writable || writing.current || busy !== null) {
      return;
    }
    const operation = Symbol();
    writing.current = operation;
    listHeading.current?.focus();
    setBusy(credentialId);
    closeRevokeConfirm();
    try {
      await client.revokeAdminCredential(credentialId);
      if (writing.current === operation) await load();
    } catch (error) {
      if (writing.current !== operation) return;
      reportFailure(error, "The credential could not be revoked.");
    } finally {
      if (writing.current === operation) {
        writing.current = null;
        setBusy(null);
      }
    }
  };

  const beforeLeave = (leave: () => void): void => {
    if (busy === "issue") return;
    if (!issued) return leave();
    const trigger = document.activeElement;
    leaveConfirmation.open({ leave }, trigger instanceof HTMLElement ? trigger : null);
  };

  const copy = async (label: string, text: string, success: () => void) => {
    // The workspace reports the clipboard outcome itself; dispatch is not success.
    if (onCopyText) return onCopyText(label, text);
    try {
      await navigator.clipboard.writeText(text);
      success();
    } catch {
      setState(current => ({ ...current, error: `Could not copy ${label}.` }));
    }
  };

  return (
    <SettingsDialog label="Admin access" onClose={onClose} returnFocus={returnFocusRef}
      busy={!client || state.loading} onRefresh={() => void load()}
      beforeLeave={beforeLeave}
      description="Each CLI or API credential is scoped to one device or integration. Its secret is shown once. Web login is managed separately.">
      <div className="dialog-body admin-access">
        {!writable && <p className="settings-hint" role="status">
          {!client ? "No active Hub session. Credentials are unavailable."
            : state.denied ? "Admin access is required to view or manage credentials."
            : "Read only · Issuing and revoking credentials requires a connected, writable admin session."}
        </p>}
        {state.error ? (
          <p className="settings-hint settings-hint-error" role="alert">
            {state.error}
          </p>
        ) : null}

        {issued ? (
          <section className="alert alert-info" role="status" aria-label="Issued Admin CLI credential">
            <div className="flex flex-col gap-2">
              <strong>Store this credential now; it is not shown again.</strong>
              <p className="mono flex flex-wrap items-center gap-2">
                <span>Credential ID: {issued.credentialId}</span>
                <span className="hub-pill hub-pill-accent">{issued.tier ?? tier}</span>
                {issued.label ? <span className="hub-pill whitespace-normal">{issued.label}</span> : null}
              </p>
              <p className="mono break-all" data-testid="issued-admin-credential">{issued.credential}</p>
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" variant="primary" ref={copyButton} onClick={() => void copy("Admin CLI credential", issued.credential, flash)}>
                  {copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
                  {copied ? "Copied" : "Copy credential"}
                </Button>
                <Button
                  size="sm"
                  onClick={() => {
                    setIssued(null);
                    clearLeave();
                    requestAnimationFrame(() => (issueButton.current ?? listHeading.current)?.focus());
                  }}
                >
                  Stored it
                </Button>
              </div>
              <div className="flex flex-col gap-1 pt-2 border-t border-subtle">
                <span className="field-label">Sign in from CLI (paste token when prompted)</span>
                <div className="flex flex-wrap items-center gap-2">
                  <code className="mono text-xs break-all" data-testid="cli-login-command">{loginCommand}</code>
                  <Button size="sm" variant="ghost" onClick={() => void copy("CLI login command", loginCommand, loginCmdCopy.flash)}>
                    {loginCmdCopy.copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
                    {loginCmdCopy.copied ? "Copied" : "Copy login command"}
                  </Button>
                </div>
              </div>
              {leaveConfirmation.value ? (
                <div className="flex flex-wrap items-center gap-2 pt-1" role="alertdialog" aria-label="Confirm closing before storing credential"
                  onKeyDown={leaveConfirmation.onKeyDown}>
                  <span className="settings-hint">Closing now permanently hides this secret.</span>
                  <Button size="sm" ref={leaveConfirmation.cancelRef} onClick={leaveConfirmation.cancel}>Keep open</Button>
                  <Button
                    size="sm"
                    variant="danger"
                    onClick={() => {
                      setIssued(null);
                      clearLeave();
                      leaveConfirmation.value?.leave();
                    }}
                  >
                    Close anyway
                  </Button>
                </div>
              ) : null}
            </div>
          </section>
        ) : null}

        {writable ? (
          <form
            className="flex flex-wrap items-end gap-2 pb-2 border-b border-subtle"
            aria-label="Issue CLI credential"
            onSubmit={(event) => {
              event.preventDefault();
              void issue();
            }}
          >
            <fieldset className="credential-tier" disabled={busy === "issue" || !!issued} aria-describedby={tierHintId}>
              <legend className="field-label">Credential tier</legend>
              <div>
                {TIERS.map(value => (
                  <label key={value}>
                    <input type="radio" name="tier" checked={tier === value} onChange={() => setTier(value)} />
                    {value}
                  </label>
                ))}
              </div>
              <span id={tierHintId} className="settings-hint">{TIER_HINT[tier]}</span>
            </fieldset>
            <label className="field flex-1 min-w-[160px]">
              <span className="field-label">Label (optional)</span>
              <input
                type="text"
                className="input"
                placeholder="e.g. MacBook Air"
                value={label}
                disabled={busy === "issue" || !!issued}
                aria-describedby={labelTooLong ? labelErrorId : undefined}
                aria-invalid={labelTooLong || undefined}
                onChange={(event) => setLabel(event.target.value)}
              />
            </label>
            <Button
              ref={issueButton}
              type="submit"
              variant="primary"
              size="sm"
              disabled={issueDisabled}
            >
              <Plus size={12} aria-hidden="true" />
              {busy === "issue" ? "Issuing…" : "Issue credential"}
            </Button>
            {labelTooLong ? (
              <p id={labelErrorId} className="settings-hint settings-hint-error w-full" role="alert">
                Label must be at most {MAX_LABEL_BYTES} UTF-8 bytes ({labelBytes} bytes).
              </p>
            ) : null}
          </form>
        ) : null}

        <div className="settings-list-head">
          <ShieldCheck size={14} aria-hidden="true" />
          <h3 className="field-label" tabIndex={-1} ref={listHeading}>CLI credentials</h3>
        </div>
        {!client || (!state.credentials.length && state.error) ? null : state.credentials.length === 0 && state.loading ? (
          <SettingsListSkeleton label="Loading credentials…" />
        ) : state.credentials.length === 0 ? (
          <p className="settings-hint">No CLI credential is issued.</p>
        ) : (
          <ul className="settings-rows" aria-label="CLI credentials">
            {state.credentials.map((credential) => (
              <li key={credential.credentialId} className="settings-row">
                <div className="settings-row-body">
                  <span className="settings-row-name flex flex-wrap items-center gap-2">
                    <span className="mono">{credential.credentialId}</span>
                    <span className={credential.tier === "readonly" ? "hub-pill" : "hub-pill hub-pill-accent"}>
                      {credential.tier ?? "admin"}
                    </span>
                  </span>
                  {credential.label && <span className="settings-row-description">{credential.label}</span>}
                  <span className="settings-row-created">
                    issued {formatTimestamp(credential.createdAtMs)}
                  </span>
                </div>
                {writable ? (
                  <>
                    <Button
                      variant="ghost"
                      aria-description={credential.credentialId}
                      size="sm"
                      style={confirmRevokeId === credential.credentialId ? { display: "none" } : undefined}
                      onClick={(event) => openRevokeConfirm(credential.credentialId, event.currentTarget)}
                      disabled={busy !== null}
                    >
                      {busy === credential.credentialId ? "Revoking…" : "Revoke"}
                    </Button>
                    {confirmRevokeId === credential.credentialId ? (
                      <div
                        className="settings-row-confirm"
                        role="group"
                        aria-label={`Confirm revoke ${credential.credentialId}`}
                        onKeyDown={revokeConfirmKeyDown}
                      >
                        <Button
                          ref={cancelRevokeRef}
                          size="sm"
                          onClick={cancelRevokeConfirm}
                          disabled={busy === credential.credentialId}
                        >
                          Cancel
                        </Button>
                        <Button
                          size="sm" variant="danger"
                          onClick={() => void revoke(credential.credentialId)}
                          disabled={busy === credential.credentialId}
                        >
                          Confirm revoke
                        </Button>
                      </div>
                    ) : null}
                  </>
                ) : null}
              </li>
            ))}
          </ul>
        )}
      </div>
    </SettingsDialog>
  );
}
