/**
 * Admin access settings (a modal over the workspace).
 *
 * Two read-only-plus-action views over the credential model: pending Admin CLI
 * Device Authorization requests (approve or deny) and issued Admin CLI credentials
 * (revoke). The shared Web login credential never appears here: it is not readable
 * by page scripts, and only the Hub CLI can rotate it.
 */

import { useCallback, useEffect, useId, useRef, useState } from "react";
import type { RefObject } from "react";
import { Loader2, RefreshCw, ShieldCheck, X } from "lucide-react";

import type { HubClient } from "../api/client";
import { describeHubError } from "../api/errors";
import type {
  AdminCredentialSummary,
  AdminDeviceRequestSummary,
} from "../api/types";
import { formatTimestamp } from "../format";
import { useEscapeLayer } from "../state/useEscapeLayer";
import { useModalFocus } from "../state/useModalFocus";

export interface AdminAccessPanelProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly client: HubClient | null;
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
}

interface AccessState {
  requests: AdminDeviceRequestSummary[];
  credentials: AdminCredentialSummary[];
  loading: boolean;
  error: string | null;
}

const EMPTY: AccessState = {
  requests: [],
  credentials: [],
  loading: true,
  error: null,
};

export function AdminAccessPanel({
  open,
  onClose,
  client,
  returnFocusRef,
}: AdminAccessPanelProps) {
  const titleId = useId();
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const { panelRef, onKeyDown } = useModalFocus<HTMLDivElement>({
    open,
    initialFocusRef: closeRef,
    fallbackRef: returnFocusRef,
  });
  useEscapeLayer(open, onClose);

  const [state, setState] = useState<AccessState>(EMPTY);
  const [busy, setBusy] = useState<string | null>(null);
  const [confirmRevokeId, setConfirmRevokeId] = useState<string | null>(null);

  const load = useCallback(async () => {
    if (!client) {
      return;
    }
    setState((current) => ({ ...current, loading: true, error: null }));
    try {
      const [requests, credentials] = await Promise.all([
        client.listAdminDeviceRequests(),
        client.listAdminCredentials(),
      ]);
      setState({
        requests: requests.requests,
        credentials: credentials.credentials,
        loading: false,
        error: null,
      });
    } catch (error) {
      setState((current) => ({
        ...current,
        loading: false,
        error: describeHubError(error, "Admin access could not be read."),
      }));
    }
  }, [client]);

  useEffect(() => {
    if (open) {
      setConfirmRevokeId(null);
      void load();
    }
  }, [open, load]);

  if (!open) {
    return null;
  }

  const decide = async (requestId: string, approve: boolean): Promise<void> => {
    if (!client) {
      return;
    }
    setBusy(requestId);
    try {
      if (approve) {
        await client.approveAdminDeviceRequest(requestId);
      } else {
        await client.denyAdminDeviceRequest(requestId);
      }
      await load();
    } catch (error) {
      setState((current) => ({
        ...current,
        error: describeHubError(error, "The device request could not be updated."),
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
    setConfirmRevokeId(null);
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

  return (
    <div
      className="backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <div
        ref={panelRef}
        className="dialog-panel"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        onKeyDown={(event) => {
          if (event.key === "Escape" && !event.defaultPrevented) {
            event.stopPropagation();
            event.preventDefault();
            onClose();
            return;
          }
          onKeyDown(event);
        }}
      >
        <div className="dialog-header">
          <div className="dialog-heading">
            <h2 className="dialog-title" id={titleId}>
              Admin access
            </h2>
            <p className="dialog-description">
              Approve CLI devices that ran <code>myrlet login</code>, and revoke
              any issued Admin CLI credential. The shared Web login credential is
              never shown.
            </p>
          </div>
          <button
            type="button"
            className="icon-button"
            aria-label="Refresh admin access"
            onClick={() => void load()}
            disabled={state.loading}
          >
            {state.loading ? (
              <Loader2 size={16} className="spin" aria-hidden="true" />
            ) : (
              <RefreshCw size={16} aria-hidden="true" />
            )}
          </button>
          <button
            ref={closeRef}
            type="button"
            className="icon-button"
            aria-label="Close admin access"
            onClick={onClose}
          >
            <X size={16} aria-hidden="true" />
          </button>
        </div>

        <div className="dialog-body">
          {state.error ? (
            <p className="settings-hint settings-hint-error" role="alert">
              {state.error}
            </p>
          ) : null}

          <div className="capability-list-head">
            <ShieldCheck size={14} aria-hidden="true" />
            <span className="field-label">Pending CLI devices</span>
          </div>
          {state.requests.length === 0 ? (
            <p className="settings-hint">No CLI device is waiting for approval.</p>
          ) : (
            <ul className="capability-rows capability-rows-capability">
              {state.requests.map((request) => (
                <li key={request.requestId} className="capability-row">
                  <div className="capability-row-body">
                    <span className="capability-row-name mono">{request.userCode}</span>
                    <span className="capability-row-description mono">
                      {request.requestId}
                    </span>
                    <span className="capability-row-created">
                      expires {formatTimestamp(request.expiresAtMs)}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="button button-primary"
                    onClick={() => void decide(request.requestId, true)}
                    disabled={busy === request.requestId}
                  >
                    Approve
                  </button>
                  <button
                    type="button"
                    className="button button-ghost"
                    onClick={() => void decide(request.requestId, false)}
                    disabled={busy === request.requestId}
                  >
                    Deny
                  </button>
                </li>
              ))}
            </ul>
          )}

          <div className="capability-list-head">
            <ShieldCheck size={14} aria-hidden="true" />
            <span className="field-label">CLI credentials</span>
          </div>
          {state.credentials.length === 0 ? (
            <p className="settings-hint">No Admin CLI credential is issued.</p>
          ) : (
            <ul className="capability-rows capability-rows-capability">
              {state.credentials.map((credential) => (
                <li key={credential.credentialId} className="capability-row">
                  <div className="capability-row-body">
                    <span className="capability-row-name mono">
                      {credential.credentialId}
                    </span>
                    <span className="capability-row-created">
                      issued {formatTimestamp(credential.createdAtMs)}
                    </span>
                  </div>
                  {confirmRevokeId === credential.credentialId ? (
                    <div className="capability-row-confirm" role="group" aria-label={`Confirm revoke ${credential.credentialId}`}>
                      <button
                        type="button"
                        className="button button-sm"
                        onClick={() => setConfirmRevokeId(null)}
                        disabled={busy === credential.credentialId}
                      >
                        Cancel
                      </button>
                      <button
                        type="button"
                        className="button button-sm button-danger"
                        onClick={() => void revoke(credential.credentialId)}
                        disabled={busy === credential.credentialId}
                      >
                        Confirm revoke
                      </button>
                    </div>
                  ) : (
                    <button
                      type="button"
                      className="button button-ghost"
                      onClick={() => setConfirmRevokeId(credential.credentialId)}
                      disabled={busy === credential.credentialId}
                    >
                      Revoke
                    </button>
                  )}
                </li>
              ))}
            </ul>
          )}
        </div>

        <div className="dialog-footer">
          <button type="button" className="button button-secondary" onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
}
