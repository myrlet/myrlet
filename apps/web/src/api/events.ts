/** A same-origin fetch stream exposes session rejection and supports cancellation. */
import type { HubStreamEvent } from "./types";
import {
  buildUrl,
  credentialedRequest,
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
  /** One parsed positioned event hint. */
  onEvent: (event: HubStreamEvent) => void;
}

/** Last positioned event observed, sent as `after_event` + `epoch` on reconnect. */
export interface EventStreamCursor {
  readonly eventSeq: number;
  readonly epochId: string;
}

export interface EventStreamOptions {
  readonly baseUrl: string;
  readonly signal: AbortSignal;
  readonly handlers: EventStreamHandlers;
  readonly cursor?: EventStreamCursor;
}

/** Only data lines carry the envelope. Comments and other SSE fields are framing. */
function parseEventFrame(frame: string): HubStreamEvent | null {
  const data = frame.split("\n")
    .filter((line) => line.startsWith("data:"))
    .map((line) => line.slice(5).trimStart())
    .join("\n");
  const value = parseJson(data);
  if (!value || typeof value !== "object" ||
      !("kind" in value) || typeof value.kind !== "string" ||
      !("createdAtMs" in value) || typeof value.createdAtMs !== "number" ||
      !("payload" in value) ||
      !("eventSeq" in value) || typeof value.eventSeq !== "number" ||
      !Number.isSafeInteger(value.eventSeq) || value.eventSeq < 0 ||
      !("epochId" in value) || typeof value.epochId !== "string" || value.epochId === "") {
    return null;
  }
  return value as HubStreamEvent;
}

/** Subscribe from `cursor` when provided; otherwise start at live events only. */
export async function openEventStream({
  baseUrl,
  signal,
  handlers,
  cursor,
}: EventStreamOptions): Promise<EventStreamOutcome> {
  const headers: Record<string, string> = {
    Accept: "text/event-stream",
    "Cache-Control": "no-cache",
  };
  const query = cursor
    ? { after_event: cursor.eventSeq, epoch: cursor.epochId }
    : undefined;
  let response: Response;
  try {
    response = await fetch(buildUrl(baseUrl, "/v1/events", query), {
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
    return "disconnected";
  }

  const body = response.body;
  if (!response.ok || !body) {
    await body?.cancel().catch(() => undefined);
    return response.status === 401 ? "unauthorized" : "disconnected";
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
