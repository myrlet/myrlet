/**
 * Admin access management for the Web UI.
 *
 * Two views over the new credential model: pending Admin CLI Device Authorization
 * requests (approve or deny) and issued Admin CLI credentials (revoke). The shared
 * Web Admin Token never appears here: it is not readable by page scripts, and only
 * the Hub CLI can rotate it.
 */

import { useCallback, useEffect, useState } from "react";
import { Check, Loader2, RefreshCw, ShieldCheck, X } from "lucide-react";

import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type {
  AdminCredentialSummary,
  AdminDeviceRequestSummary,
} from "../api/types";

export interface AdminAccessPanelProps {
  client: HubClient | null;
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

export function AdminAccessPanel({ client }: AdminAccessPanelProps) {
  const [state, setState] = useState<AccessState>(EMPTY);
  const [revoking, setRevoking] = useState<string | null>(null);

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
        error: error instanceof HubApiError ? error.describe() : String(error),
      }));
    }
  }, [client]);

  useEffect(() => {
    void load();
  }, [load]);

  const decide = useCallback(
    async (requestId: string, approve: boolean) => {
      if (!client) {
        return;
      }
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
          error: error instanceof HubApiError ? error.describe() : String(error),
        }));
      }
    },
    [client, load],
  );

  const revoke = useCallback(
    async (credentialId: string) => {
      if (!client) {
        return;
      }
      setRevoking(credentialId);
      try {
        await client.revokeAdminCredential(credentialId);
        await load();
      } catch (error) {
        setState((current) => ({
          ...current,
          error: error instanceof HubApiError ? error.describe() : String(error),
        }));
      } finally {
        setRevoking(null);
      }
    },
    [client, load],
  );

  return (
    <section className="admin-access" aria-label="Admin access">
      <header className="admin-access-header">
        <h2 className="admin-access-title">
          <ShieldCheck size={16} aria-hidden="true" /> Admin access
        </h2>
        <button
          type="button"
          className="icon-button"
          onClick={() => void load()}
          aria-label="Refresh admin access"
          disabled={state.loading}
        >
          {state.loading ? (
            <Loader2 size={14} className="spin" aria-hidden="true" />
          ) : (
            <RefreshCw size={14} aria-hidden="true" />
          )}
        </button>
      </header>

      {state.error ? (
        <p className="admin-access-error" role="alert">
          {state.error}
        </p>
      ) : null}

      <h3 className="admin-access-subtitle">Pending CLI devices</h3>
      {state.requests.length === 0 ? (
        <p className="admin-access-empty">No CLI device is waiting for approval.</p>
      ) : (
        <ul className="admin-access-list">
          {state.requests.map((request) => (
            <li key={request.requestId} className="admin-access-row">
              <span className="admin-access-code mono">{request.userCode}</span>
              <span className="admin-access-id mono">{request.requestId}</span>
              <span className="admin-access-actions">
                <button
                  type="button"
                  className="button button-secondary"
                  onClick={() => void decide(request.requestId, true)}
                >
                  <Check size={14} aria-hidden="true" /> Approve
                </button>
                <button
                  type="button"
                  className="button button-ghost"
                  onClick={() => void decide(request.requestId, false)}
                >
                  <X size={14} aria-hidden="true" /> Deny
                </button>
              </span>
            </li>
          ))}
        </ul>
      )}

      <h3 className="admin-access-subtitle">CLI credentials</h3>
      {state.credentials.length === 0 ? (
        <p className="admin-access-empty">No Admin CLI credential is issued.</p>
      ) : (
        <ul className="admin-access-list">
          {state.credentials.map((credential) => (
            <li key={credential.credentialId} className="admin-access-row">
              <span className="admin-access-id mono">{credential.credentialId}</span>
              <span className="admin-access-issued">
                {new Date(credential.createdAtMs).toLocaleString()}
              </span>
              <button
                type="button"
                className="button button-ghost"
                onClick={() => void revoke(credential.credentialId)}
                disabled={revoking === credential.credentialId}
              >
                Revoke
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
