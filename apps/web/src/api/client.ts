/** Typed Hub Admin API. The browser owns the same-origin HttpOnly session. */
import { openEventStream, type EventStreamCursor, type EventStreamHandlers, type EventStreamOutcome } from "./events";
import { normalizeBaseUrl } from "./http";
import { tasks } from "./tasks";
import { collaboration } from "./collaboration";
import { messages } from "./messages";
import { spaces } from "./spaces";
import { workers } from "./workers";
import { admin } from "./admin";

export interface HubClientOptions {
  /** Hub origin such as `https://hub.example:4140`; `""` means same-origin. */
  readonly baseUrl: string;
}

const resources = { ...tasks, ...collaboration, ...messages, ...spaces, ...workers, ...admin };
type Resources = typeof resources;
export interface HubClient extends Resources {}

/** One client per authenticated session. */
export class HubClient {
  readonly baseUrl: string;

  constructor(options: HubClientOptions) {
    this.baseUrl = normalizeBaseUrl(options.baseUrl);
  }

  /** Stream invalidation hints; framing and lifecycle live in `api/events.ts`. */
  async openEvents(
    signal: AbortSignal,
    handlers: EventStreamHandlers,
    cursor?: EventStreamCursor,
  ): Promise<EventStreamOutcome> {
    return openEventStream({
      baseUrl: this.baseUrl,
      signal,
      handlers,
      cursor,
    });
  }
}

// Keep domain methods on the prototype, non-enumerable like native class methods.
for (const [name, value] of Object.entries(resources)) {
  Object.defineProperty(HubClient.prototype, name, { value, writable: true, configurable: true });
}
