import "../shared/ui/settings-dialog.css";
import { Button } from "../shared/ui/Button";
import { useEffect, useRef, useState, type RefObject } from "react";
import { Webhook } from "lucide-react";
import type { HubClient } from "../api/client";
import type { WebhookDeliveryReceipt, WebhookRecord, WebhookTestResponse } from "../api/types";
import { HubApiError } from "../api/http";
import { describeHubError } from "../api/errors";
import { formatCompactDateTime, formatTimestamp } from "../format";
import { SettingsDialog } from "../shared/ui/SettingsDialog";
import { WebhookListSkeleton } from "../shared/ui/Skeleton";

function Outcome({ receipt }: { receipt: WebhookTestResponse }) {
  const { statusCode, error, latencyMs } = receipt;
  const delivered = !error && statusCode != null && statusCode >= 200 && statusCode < 300;
  return <span className="webhook-outcome" data-failed={!delivered || undefined}>
    {delivered ? "Delivered" : error ?? "Delivery failed"} · {statusCode == null ? "No HTTP response" : `HTTP ${statusCode}`} · {latencyMs} ms
  </span>;
}

export function WebhooksPanel({ client, canTest, failSession, onClose, returnFocusRef }: {
  client: HubClient;
  canTest: boolean;
  failSession: (client: HubClient) => void;
  onClose: () => void;
  returnFocusRef: RefObject<HTMLButtonElement | null>;
}) {
  const [webhooks, setWebhooks] = useState<WebhookRecord[]>();
  const [receipts, setReceipts] = useState<WebhookDeliveryReceipt[]>();
  const [error, setError] = useState("");
  const [revision, refresh] = useState(0);
  const [loading, setLoading] = useState(true);
  const [target, setTarget] = useState("");
  const [sending, setSending] = useState(false);
  const [test, setTest] = useState<WebhookTestResponse>();
  const [testError, setTestError] = useState("");
  const pending = useRef<AbortController | null>(null);
  const id = target.trim();
  const valid = /^[a-z0-9][a-z0-9._-]{0,63}$/.test(id);
  useEffect(() => () => pending.current?.abort(), [client]);
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setLoading(true);
    setError("");
    const deliveriesReq = client.listWebhookDeliveries(signal).then(page => {
      if (!signal.aborted) setReceipts(page.deliveries);
    }).catch(cause => {
      if (signal.aborted) return;
      if (cause instanceof HubApiError && cause.status === 401) failSession(client);
      if (cause instanceof HubApiError && cause.status === 403) setReceipts(undefined);
      setError(describeHubError(cause, "Could not read deliveries."));
    });
    const webhooksReq = typeof client.listWebhooks === "function"
      ? client.listWebhooks(signal).then(page => {
          if (!signal.aborted) setWebhooks(page.webhooks);
        }).catch(() => {
          if (!signal.aborted) setWebhooks(undefined);
        })
      : Promise.resolve();
    void Promise.all([deliveriesReq, webhooksReq]).finally(() => {
      if (!signal.aborted) setLoading(false);
    });
    return () => controller.abort();
  }, [client, failSession, revision]);

  async function sendTest() {
    if (!valid || !canTest || pending.current) return;
    const controller = new AbortController();
    pending.current = controller;
    setSending(true);
    setTest(undefined);
    setTestError("");
    try {
      const receipt = await client.testWebhook(id, controller.signal);
      if (controller.signal.aborted) return;
      setTest(receipt);
      refresh(n => n + 1);
    } catch (cause) {
      if (controller.signal.aborted) return;
      if (cause instanceof HubApiError && cause.status === 401) failSession(client);
      setTestError(cause instanceof HubApiError && cause.status === 404 ? "Webhook ID not configured."
        : describeHubError(cause, "Could not confirm test delivery."));
    } finally {
      pending.current = null;
      if (!controller.signal.aborted) setSending(false);
    }
  }
  return <SettingsDialog
    label="Webhooks & deliveries"
    icon={<Webhook size={15} aria-hidden="true" />}
    description="Unified Standard Webhooks deliveries across static hub.yaml endpoints, connectivity tests, and dynamic MCP Events subscriptions. The most recent 50 completed receipts since Hub startup are kept in memory, newest first; manage static endpoints in hub.yaml."
    onClose={onClose}
    onRefresh={() => refresh(n => n + 1)}
    busy={loading}
    returnFocus={returnFocusRef}
  >
    <div className="dialog-body webhook-body">
      {canTest && <div>
        <label htmlFor="webhook-id">Webhook ID</label>
        <form className="webhook-test" onSubmit={(e) => { e.preventDefault(); void sendTest(); }}>
          <input id="webhook-id" className="input mono" list="recent-webhooks" autoComplete="off" value={target} disabled={sending}
            placeholder="Configured ID" onChange={e => { setTarget(e.target.value); setTest(undefined); setTestError(""); }} />
          <datalist id="recent-webhooks">
            {[...new Set([...(webhooks?.map(item => item.id) ?? []), ...(receipts?.map(item => item.webhookId) ?? [])])].map(value => (
              <option key={value} value={value} />
            ))}
          </datalist>
          <Button type="submit" disabled={!valid || sending}>{sending ? "Sending…" : "Send test"}</Button>
        </form>
        {id && !valid && <p role="alert">Use up to 64 lowercase letters, digits, dots, underscores or hyphens. Start with a letter or digit.</p>}
        {testError && <p role="alert">{testError}</p>}
        {test && <p role="status">{test.webhookId} · <Outcome receipt={test} /></p>}
      </div>}
      {webhooks && webhooks.length > 0 && (
        <section aria-label="Configured webhooks" className="pb-3">
          <h3>Configured webhooks ({webhooks.length})</h3>
          {webhooks.map(item => (
            <article key={item.id}>
              <div className="flex flex-wrap items-center gap-2">
                <strong className="mono">{item.id}</strong>
                <span className={item.enabled ? "hub-pill hub-pill-accent" : "hub-pill"}>
                  {item.enabled ? "Enabled" : "Paused"}
                </span>
                <span className="hub-pill">{item.source}</span>
                {item.hasSecret ? <span className="hub-pill">HMAC secret</span> : null}
                {item.hasBearerToken ? <span className="hub-pill">Bearer token</span> : null}
                {item.headerNames.length > 0 ? (
                  <span className="hub-pill mono whitespace-normal" title="Custom header names (values are never shown)">
                    Headers: {item.headerNames.join(", ")}
                  </span>
                ) : null}
              </div>
              <div className="mono text-xs">{item.url}</div>
              {item.events.length > 0 ? (
                <div className="text-xs text-muted">Events: {item.events.join(", ")}</div>
              ) : null}
            </article>
          ))}
        </section>
      )}
      <section aria-label="Recent deliveries">
        <h3>Recent deliveries</h3>
        {error && <p role="alert">{error}</p>}
        {loading && !receipts && <WebhookListSkeleton />}
        {!loading && !error && !receipts?.length && <p className="text-muted">No recent delivery receipts.</p>}
        {receipts?.map(item => <article key={`${item.webhookId}/${item.eventId}`}>
          <time title={formatTimestamp(item.timestampMs)}>{formatCompactDateTime(item.timestampMs)}</time>
          <strong>{item.webhookId}</strong> · <span className="mono" title={item.eventId}>{item.eventType}</span>
          <div><Outcome receipt={item} /> · {item.attempts} {item.attempts === 1 ? "attempt" : "attempts"}</div>
        </article>)}
      </section>
    </div>
  </SettingsDialog>;
}
