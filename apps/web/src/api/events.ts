/** A same-origin fetch stream exposes session rejection and supports cancellation. */
import type { HubEventEnvelope } from "./types";
import {
  HubApiError,
  buildUrl,
  credentialedRequest,
  errorFromBody,
  isAbortError,
  parseJson,
} from "./http";

/** Terminal reason an event stream stopped; the caller decides how to retry. */
export type EventStreamOutcome =
  | "aborted"
  | "unauthorized"
  | "disconnected"
  | "ended";

export interface EventStreamHandlers {
  /** The stream is open and authenticated. */
  onOpen?: () => void;
  /** One parsed invalidation hint. */
  onEvent: (event: HubEventEnvelope) => void;
  /** The token was rejected; the stream is gone. */
  onUnauthorized?: (error: HubApiError) => void;
  /** A transient network/stream failure; retry with backoff. */
  onDisconnect?: (error?: unknown) => void;
}

export interface EventStreamOptions {
  readonly baseUrl: string;
  readonly signal: AbortSignal;
  readonly handlers: EventStreamHandlers;
}

/** Only data lines carry the envelope. Comments and other SSE fields are framing. */
function parseEventFrame(frame: string): HubEventEnvelope | null {
  const data = frame.split("\n")
    .filter((line) => line.startsWith("data:"))
    .map((line) => line.slice(5).trimStart())
    .join("\n");
  const value = parseJson(data);
  if (!value || typeof value !== "object" || !("kind" in value) || typeof value.kind !== "string" ||
      !("createdAtMs" in value) || typeof value.createdAtMs !== "number" || !("payload" in value)) {
    return null;
  }
  return value as HubEventEnvelope;
}

async function readStreamError(response: Response): Promise<HubApiError> {
  let text = "";
  try {
    text = await response.text();
  } catch {
    text = "";
  }
  return errorFromBody(response.status, parseJson(text));
}

/** Subscribe without a replay position. Each open starts a fresh observation. */
export async function openEventStream({
  baseUrl,
  signal,
  handlers,
}: EventStreamOptions): Promise<EventStreamOutcome> {
  const headers: Record<string, string> = {
    Accept: "text/event-stream",
    "Cache-Control": "no-cache",
  };
  let response: Response;
  try {
    response = await fetch(buildUrl(baseUrl, "/v1/events"), {
      method: "GET",
      headers,
      signal,
      cache: "no-store",
      ...credentialedRequest(),
    });
  } catch (error) {
    if (signal.aborted || isAbortError(error)) {
      return "aborted";
    }
    handlers.onDisconnect?.(error);
    return "disconnected";
  }

  if (!response.ok) {
    const error = await readStreamError(response);
    if (response.status === 401) {
      handlers.onUnauthorized?.(error);
      return "unauthorized";
    }
    handlers.onDisconnect?.(error);
    return "disconnected";
  }

  const body = response.body;
  if (!body) {
    handlers.onDisconnect?.(
      new HubApiError(
        response.status,
        "StreamUnavailable",
        "The Hub returned an event stream without a body.",
      ),
    );
    return "disconnected";
  }

  if (signal.aborted) {
    await body.cancel();
    return "aborted";
  }
  handlers.onOpen?.();

  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";

  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) {
        break;
      }
      buffer += decoder.decode(value, { stream: true });
      buffer = buffer.replace(/\r\n/g, "\n");

      let boundary = buffer.indexOf("\n\n");
      while (boundary !== -1) {
        const frame = buffer.slice(0, boundary);
        buffer = buffer.slice(boundary + 2);
        const event = parseEventFrame(frame);
        if (event && !signal.aborted) {
          handlers.onEvent(event);
        }
        boundary = buffer.indexOf("\n\n");
      }
    }

    return signal.aborted ? "aborted" : "ended";
  } catch (error) {
    if (signal.aborted || isAbortError(error)) {
      return "aborted";
    }
    handlers.onDisconnect?.(error);
    return "disconnected";
  } finally {
    try {
      reader.releaseLock();
    } catch {
      // The reader was already released; nothing to do.
    }
    try {
      await body.cancel();
    } catch {
      // The stream is already closed or errored.
    }
  }
}
