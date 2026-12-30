import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { HubClient } from "../api/client";
import { WebhooksPanel } from "./WebhooksPanel";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("reports an HTTP target failure even when the Hub accepted the test, then reads receipts again", async () => {
  const client = new HubClient({ baseUrl: "" });
  const receipt = { webhookId: "notify", eventId: "evt_1", latencyMs: 234, statusCode: 502, error: "non-2xx response" };
  const load = vi.spyOn(client, "listWebhookDeliveries").mockResolvedValueOnce({ deliveries: [] })
    .mockResolvedValue({ deliveries: [{ ...receipt, attempts: 1, timestampMs: 1000, eventType: "webhook.test" }] });
  const send = vi.spyOn(client, "testWebhook").mockResolvedValue(receipt);
  render(<WebhooksPanel client={client} canTest failSession={vi.fn()} onClose={vi.fn()} returnFocusRef={{ current: null }} />);
  await screen.findByText("No recent delivery receipts.");
  const input = screen.getByLabelText("Webhook ID");
  const button = screen.getByRole("button", { name: "Send test" });
  fireEvent.change(input, { target: { value: "bad/target" } });
  expect(button.hasAttribute("disabled")).toBe(true);
  fireEvent.change(input, { target: { value: "notify" } });
  expect(send).not.toHaveBeenCalled();
  fireEvent.click(button);
  fireEvent.click(button);
  expect(button.hasAttribute("disabled")).toBe(true);
  await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
  expect(send).toHaveBeenCalledTimes(1);
  expect(send).toHaveBeenCalledWith("notify", expect.any(AbortSignal));
  expect(await screen.findByText("webhook.test")).toBeTruthy();
  expect(screen.getAllByText(/non-2xx response · HTTP 502/)).toHaveLength(2);
  expect(screen.queryByText(/Delivered/)).toBeNull();
});

it("keeps delivery history read-only and distinguishes no response from HTTP zero", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listWebhookDeliveries").mockResolvedValue({ deliveries: [{
    webhookId: "notify", eventId: "evt_2", latencyMs: 10000, statusCode: null, error: "timed out",
    attempts: 4, timestampMs: 1000, eventType: "task.failed",
  }] });
  render(<WebhooksPanel client={client} canTest={false} failSession={vi.fn()} onClose={vi.fn()} returnFocusRef={{ current: null }} />);
  expect(await screen.findByText(/timed out · No HTTP response/)).toBeTruthy();
  expect(screen.queryByText("Send test")).toBeNull();
});

it("describes unified Standard Webhooks receipts across static, test, and dynamic MCP deliveries", async () => {
  const client = new HubClient({ baseUrl: "" });
  vi.spyOn(client, "listWebhookDeliveries").mockResolvedValue({ deliveries: [] });
  render(<WebhooksPanel client={client} canTest failSession={vi.fn()} onClose={vi.fn()} returnFocusRef={{ current: null }} />);
  const description = await screen.findByText(/Unified Standard Webhooks deliveries/);
  expect(description.textContent).toContain("static hub.yaml endpoints");
  expect(description.textContent).toContain("dynamic MCP Events subscriptions");
  expect(description.textContent).toContain("most recent 50 completed receipts");
});

it("lists configured webhooks with headerNames alongside hasSecret and hasBearerToken", async () => {
  const client = new HubClient({ baseUrl: "" });
  const url = `https://hooks.example.test/${"release".repeat(22)}`;
  vi.spyOn(client, "listWebhookDeliveries").mockResolvedValue({ deliveries: [] });
  vi.spyOn(client, "listWebhooks").mockResolvedValue({
    webhooks: [
      {
        id: "openclaw-ops",
        url,
        events: ["task.failed", "inbox.decision.created"],
        spaceId: null,
        taskId: null,
        workerId: null,
        enabled: true,
        hasSecret: true,
        hasBearerToken: true,
        headerNames: ["X-Custom-Auth", "X-Tenant"],
        source: "dynamic",
        createdAtMs: 1000,
        updatedAtMs: 2000,
      },
    ],
  });
  render(<WebhooksPanel client={client} canTest failSession={vi.fn()} onClose={vi.fn()} returnFocusRef={{ current: null }} />);
  expect(await screen.findByText("openclaw-ops")).toBeTruthy();
  expect(screen.getByText(url)).toBeTruthy();
  expect(screen.getByText("HMAC secret")).toBeTruthy();
  expect(screen.getByText("Bearer token")).toBeTruthy();
  expect(screen.getByText("Headers: X-Custom-Auth, X-Tenant")).toBeTruthy();
});
