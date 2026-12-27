/**
 * Admin access settings (a modal over the workspace).
 *
 * Issues new per-device Admin CLI credentials (the secret is shown once) and lists or
 * revokes issued credentials. The shared Web login credential never appears here: it is
 * not readable by page scripts, and only the Hub CLI can rotate it.
 */

import { Button } from "../shared/ui/Button";
import { useCallback, useEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { Check, Copy, Plus, ShieldCheck } from "lucide-react";

import type { HubClient } from "../api/client";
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
const TIER_LABELS: Readonly<Record<ApiCredentialTier, string>> = {
  admin: "admin",
  owner: "owner",
  readonly: "readonly",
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

  const inFlight = useRef<{ client: HubClient; again: boolean } | null>(null);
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
        setState((current) => ({
          ...current,
          loading: false,
          error: describeHubError(error, "Admin access could not be read."),
        }));
      }
    } while (read.again);
    inFlight.current = null;
  }, [client]);

  useEffect(() => {
    if (open) {
      closeRevokeConfirm();
      setIssued(null);
      setTier("admin");
      setLabel("");
      clearLeave();
      void load();
    }
    return () => { inFlight.current = null; };
  }, [clearLeave, closeRevokeConfirm, open, load]);

  const lastRevision = useRef(revision);
  useEffect(() => {
    if (open && lastRevision.current !== revision) void load();
    lastRevision.current = revision;
  }, [open, load, revision]);

  if (!open) {
    return null;
  }

  const issueDisabled = busy !== null || issued !== null || labelTooLong;
  const issue = async (): Promise<void> => {
    if (!client || issueDisabled) {
      return;
    }
    closeRevokeConfirm();
    setBusy("issue");
    try {
      const request = trimmedLabel ? { tier, label: trimmedLabel } : { tier };
      const response = await client.issueAdminCredential(request);
      setIssued(response);
      setLabel("");
      void load();
    } catch (error) {
      setState((current) => ({
        ...current,
        error: describeHubError(error, "The CLI/API credential could not be issued."),
      }));
    } finally {
      setBusy(null);
    }
  };

  const revoke = async (credentialId: string): Promise<void> => {
    if (!client || busy !== null) {
      return;
    }
    setBusy(credentialId);
    closeRevokeConfirm();
    try {
      await client.revokeAdminCredential(credentialId);
      await load();
    } catch (error) {
      setState((current) => ({
        ...current,
        error: describeHubError(error, "The credential could not be revoked."),
      }));
    } finally {
      setBusy(null);
    }
  };

  const beforeLeave = (leave: () => void): void => {
    if (busy === "issue") return;
    if (!issued) return leave();
    const trigger = document.activeElement;
    leaveConfirmation.open({ leave }, trigger instanceof HTMLElement ? trigger : null);
  };

  const copyIssuedCredential = (): void => {
    if (!issued) return;
    if (onCopyText) {
      onCopyText("Admin CLI credential", issued.credential);
    } else {
      void navigator.clipboard?.writeText(issued.credential).catch(() => undefined);
    }
    flash();
  };

  const copyLoginCommand = (): void => {
    if (onCopyText) {
      onCopyText("CLI login command", loginCommand);
    } else {
      void navigator.clipboard?.writeText(loginCommand).catch(() => undefined);
    }
    loginCmdCopy.flash();
  };

  return (
    <SettingsDialog label="Admin access" onClose={onClose} returnFocus={returnFocusRef}
      busy={state.loading} onRefresh={() => void load()}
      beforeLeave={beforeLeave}
      description="Issue per-device CLI/API credentials scoped to admin, owner, or readonly, or revoke issued ones. The secret is shown once; only its verifier is stored. The shared Web login credential is never shown.">
      <div className="dialog-body">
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
                <span className="hub-pill hub-pill-accent">{TIER_LABELS[issued.tier ?? tier]}</span>
                {issued.label ? <span className="hub-pill">{issued.label}</span> : null}
              </p>
              <p className="mono break-all" data-testid="issued-admin-credential">{issued.credential}</p>
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" variant="primary" onClick={copyIssuedCredential}>
                  {copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
                  {copied ? "Copied" : "Copy credential"}
                </Button>
                <Button
                  size="sm"
                  onClick={() => {
                    setIssued(null);
                    clearLeave();
                  }}
                >
                  Stored it
                </Button>
              </div>
              <div className="flex flex-col gap-1 pt-2 border-t border-subtle">
                <span className="field-label">Sign in from CLI (paste token when prompted)</span>
                <div className="flex flex-wrap items-center gap-2">
                  <code className="mono text-xs break-all" data-testid="cli-login-command">{loginCommand}</code>
                  <Button size="sm" variant="ghost" onClick={copyLoginCommand}>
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

        {canManage ? (
          <form
            className="flex flex-wrap items-end gap-2 pb-2 border-b border-subtle"
            aria-label="Issue CLI credential"
            onSubmit={(event) => {
              event.preventDefault();
              void issue();
            }}
          >
            <label className="field">
              <span className="field-label">Tier</span>
              <select
                aria-label="Credential tier"
                className="input"
                value={tier}
                disabled={busy === "issue"}
                onChange={(event) => setTier(event.target.value as ApiCredentialTier)}
              >
                <option value="admin">admin — full access</option>
                <option value="owner">owner — tasks &amp; collaboration</option>
                <option value="readonly">readonly — global read-only</option>
              </select>
            </label>
            <label className="field flex-1 min-w-[160px]">
              <span className="field-label">Label (optional)</span>
              <input
                type="text"
                className="input"
                placeholder="e.g. MacBook Air"
                value={label}
                disabled={busy === "issue"}
                aria-invalid={labelTooLong || undefined}
                onChange={(event) => setLabel(event.target.value)}
              />
            </label>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={issueDisabled}
            >
              <Plus size={12} aria-hidden="true" />
              {busy === "issue" ? "Issuing…" : "Issue credential"}
            </Button>
            {labelTooLong ? (
              <p className="settings-hint settings-hint-error w-full" role="alert">
                Label must be at most {MAX_LABEL_BYTES} UTF-8 bytes ({labelBytes} bytes).
              </p>
            ) : null}
          </form>
        ) : null}

        <div className="settings-list-head">
          <ShieldCheck size={14} aria-hidden="true" />
          <span className="field-label">CLI credentials</span>
          {!canManage ? <span className="settings-hint ml-auto">Read only</span> : null}
        </div>
        {state.credentials.length === 0 && state.loading ? (
          <SettingsListSkeleton label="Loading credentials…" />
        ) : state.credentials.length === 0 ? (
          <p className="settings-hint">No CLI credential is issued.</p>
        ) : (
          <ul className="settings-rows">
            {state.credentials.map((credential) => (
              <li key={credential.credentialId} className="settings-row">
                <div className="settings-row-body">
                  <span className="settings-row-name flex flex-wrap items-center gap-2">
                    <span className="mono">{credential.credentialId}</span>
                    <span className={credential.tier === "readonly" ? "hub-pill" : "hub-pill hub-pill-accent"}>
                      {TIER_LABELS[credential.tier ?? "admin"]}
                    </span>
                    {credential.label ? <span className="text-secondary font-normal">{credential.label}</span> : null}
                  </span>
                  <span className="settings-row-created">
                    issued {formatTimestamp(credential.createdAtMs)}
                  </span>
                </div>
                {canManage ? (
                  <>
                    <Button
                      variant="ghost"
                      style={confirmRevokeId === credential.credentialId ? { display: "none" } : undefined}
                      onClick={(event) => openRevokeConfirm(credential.credentialId, event.currentTarget)}
                      disabled={busy !== null}
                    >
                      Revoke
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
