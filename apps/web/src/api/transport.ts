/** Non-streaming Hub requests. SSE owns its own reconnect and cancellation outcomes. */
import {
  buildUrl, credentialedRequest, errorFromBody, HubApiError, isAbortError, parseJson, type QueryParams,
} from "./http";

type Method = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";
interface RequestOptions {
  readonly body?: unknown;
  readonly idempotencyKey?: string;
  readonly signal?: AbortSignal;
  readonly query?: QueryParams;
}

/** The MCP probe inspects status and Allow directly, even on non-2xx responses. */
export async function send(
  baseUrl: string, method: Method, path: string, options: RequestOptions, accept = "application/json",
): Promise<Response> {
  const { body, idempotencyKey, signal, query } = options;
  const headers: Record<string, string> = { Accept: accept };
  if (idempotencyKey) headers["Idempotency-Key"] = idempotencyKey;
  if (body !== undefined) headers["Content-Type"] = "application/json";
  signal?.throwIfAborted();
  let response: Response;
  try {
    response = await fetch(buildUrl(baseUrl, path, query), {
      method, headers, signal, cache: "no-store", ...credentialedRequest(),
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch (error) {
    signal?.throwIfAborted();
    if (isAbortError(error)) throw error;
    throw new HubApiError(0, "NetworkError", "The Hub could not be reached. Check the Hub URL and that the Hub is running.");
  }
  signal?.throwIfAborted();
  return response;
}

/** JSON and downloads share one failure path. A cancelled body is not an HTTP error. */
async function checked(
  baseUrl: string, method: Method, path: string, options: RequestOptions, accept?: string,
): Promise<Response> {
  const response = await send(baseUrl, method, path, options, accept);
  if (response.ok) return response;
  let body: unknown;
  try {
    body = parseJson(await response.text());
  } catch (error) {
    if (isAbortError(error)) throw error;
    // Unreadable failure bodies still have a useful HTTP status.
  }
  options.signal?.throwIfAborted();
  throw errorFromBody(response.status, body);
}

export async function json<T>(
  baseUrl: string, method: Method, path: string, options: RequestOptions = {},
): Promise<T> {
  const response = await checked(baseUrl, method, path, options);
  if (response.status === 204) return undefined as T;
  const parsed = parseJson(await response.text());
  options.signal?.throwIfAborted();
  if (parsed === undefined) {
    throw new HubApiError(response.status, "InvalidResponse", "The Hub returned a response that could not be read.");
  }
  return parsed as T;
}

export async function downloadBlob(baseUrl: string, path: string, signal?: AbortSignal): Promise<Blob> {
  const response = await checked(baseUrl, "GET", path, { signal }, "application/octet-stream, application/json");
  const blob = await response.blob();
  signal?.throwIfAborted();
  return blob;
}
