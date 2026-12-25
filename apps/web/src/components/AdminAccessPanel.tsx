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
  IssueAdminCredentialResponse,
} from "../api/types";
import { formatTimestamp } from "../format";
import { useCopyFeedback } from "../shared/hooks/useCopyFeedback";
import { SettingsDialog } from "../shared/ui/SettingsDialog";
import { SettingsListSkeleton } from "../shared/ui/Skeleton";
import { useInlineConfirmation } from "../shared/ui/useInlineConfirmation";

export interface AdminAccessPanelProps {
  readonly revision?: number;
  readonly open: boolean;
  readonly onClose: () => void;
  readonly client: HubClient | null;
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
  canManage = true,
  onCopyText,
  returnFocusRef,
}: AdminAccessPanelProps) {

  const [state, setState] = useState<AccessState>(EMPTY);
  const [issued, setIssued] = useState<IssueAdminCredentialResponse | null>(null);
  const [confirmCloseIssued, setConfirmCloseIssued] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const { copied, flash } = useCopyFeedback();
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
      setConfirmCloseIssued(false);
      void load();
    }
    return () => { inFlight.current = null; };
  }, [closeRevokeConfirm, open, load]);

  const lastRevision = useRef(revision);
  useEffect(() => {
    if (open && lastRevision.current !== revision) void load();
    lastRevision.current = revision;
  }, [open, load, revision]);

  if (!open) {
    return null;
  }

  const issue = async (): Promise<void> => {
    if (!client) {
      return;
    }
    setBusy("issue");
    try {
      const response = await client.issueAdminCredential();
      setIssued(response);
      await load();
    } catch (error) {
      setState((current) => ({
        ...current,
        error: describeHubError(error, "The Admin CLI credential could not be issued."),
      }));
    } finally {
      setBusy(null);
    }
  };

  const revoke = async (credentialId: string): Promise<void> => {
    if (!client) {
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

  const requestClose = (): void => {
    if (issued !== null) {
      setConfirmCloseIssued(true);
      return;
    }
    onClose();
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

  return (
    <SettingsDialog label="Admin access" onClose={requestClose} returnFocus={returnFocusRef}
      busy={state.loading} onRefresh={() => void load()}
      description="Issue a new per-device Admin CLI credential, or revoke an issued one. The secret is shown once; only its verifier is stored. The shared Web login credential is never shown.">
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
              <p className="mono">Credential ID: {issued.credentialId}</p>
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
                    setConfirmCloseIssued(false);
                  }}
                >
                  Stored it
                </Button>
              </div>
              {confirmCloseIssued ? (
                <div className="flex flex-wrap items-center gap-2 pt-1" role="alertdialog" aria-label="Confirm closing before storing credential">
                  <span className="settings-hint">Closing now permanently hides this secret.</span>
                  <Button size="sm" onClick={() => setConfirmCloseIssued(false)}>Keep open</Button>
                  <Button
                    size="sm"
                    variant="danger"
                    onClick={() => {
                      setIssued(null);
                      setConfirmCloseIssued(false);
                      onClose();
                    }}
                  >
                    Close anyway
                  </Button>
                </div>
              ) : null}
            </div>
          </section>
        ) : null}

        <div className="settings-list-head">
          <ShieldCheck size={14} aria-hidden="true" />
          <span className="field-label">CLI credentials</span>
          {canManage ? (
            <Button
              variant="primary" size="sm" className="ml-auto"
              onClick={() => void issue()}
              disabled={busy === "issue"}
            >
              <Plus size={12} aria-hidden="true" />
              Issue credential
            </Button>
          ) : (
            <span className="settings-hint ml-auto">Read only</span>
          )}
        </div>
        {state.credentials.length === 0 && state.loading ? (
          <SettingsListSkeleton label="Loading credentials…" />
        ) : state.credentials.length === 0 ? (
          <p className="settings-hint">No Admin CLI credential is issued.</p>
        ) : (
          <ul className="settings-rows">
            {state.credentials.map((credential) => (
              <li key={credential.credentialId} className="settings-row">
                <div className="settings-row-body">
                  <span className="settings-row-name mono">
                    {credential.credentialId}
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
                      disabled={busy === credential.credentialId}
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
