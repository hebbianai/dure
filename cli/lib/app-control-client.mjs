import { APP_SSH_HOST_ADVICE } from "./app-ssh-hosts.mjs";
import { parseLocalApiHealth } from "./contracts/local-api-health.mjs";
import { loopbackFetch } from "./loopback-fetch.mjs";

const DEFAULT_MAX_RESPONSE_BYTES = 1024 * 1024;
const MAX_CONFIGURED_RESPONSE_BYTES = 32 * 1024 * 1024;
const REQUEST_TIMEOUT_MS = 60_000;
const SSH_HOST_LOOKUP_CAPABILITY = "ssh_hosts.get_v1";
// An app makes its token when it starts and leaves its descriptor behind when
// it quits, so "unauthorized" is another app that has since taken the port.
const APP_CONNECTION_ERRORS = new Set([
  "client_unavailable", "client_descriptor_invalid", "client_request_failed",
  "client_request_timeout", "client_response_failed", "client_response_invalid",
  "unauthorized",
]);

const CONNECTION_ADVICE =
  "Run dure diagnostics --json for the selected channel and session-preserving recovery. A connection failure does not prove session exit; inspect the original delivery before resending.";

/** `text` ended with a full stop, so advice can follow it. The app's own
 * messages often have none. */
function asSentence(text) {
  return /[.!?]$/.test(text) ? text : `${text}.`;
}

export class AppControlClientError extends Error {
  /** `options.advice` says what to do next, in place of the general advice
   * after a connection failure. */
  constructor(code, message, { advice, ...options } = {}) {
    const next = advice ?? (APP_CONNECTION_ERRORS.has(code) ? CONNECTION_ADVICE : undefined);
    super(next === undefined ? message : `${asSentence(message)} ${next}`, options);
    this.name = "AppControlClientError";
    this.code = code;
  }
}

/** Whether the app could not be reached or answered unreadably, rather than refusing the request. */
export function isAppConnectionError(error) {
  return error instanceof AppControlClientError && APP_CONNECTION_ERRORS.has(error.code);
}

export function publicAppControlIdentity(descriptor) {
  const identity = {};
  for (const [key, value] of [
    ["channel", descriptor?.channel],
    ["generation", descriptor?.generation],
    ["buildId", descriptor?.buildId],
  ]) {
    if (typeof value === "string" && value.length > 0 && value.length <= 256 && !/[\u0000-\u001f\u007f]/.test(value)) {
      identity[key] = value;
    }
  }
  return identity;
}

/** Whether the connected app speaks `feature` inside its `capability`
 * contract. A feature is negotiated within the contract it extends, so it
 * takes no capability slot (#1289); the app lists them by capability in its
 * descriptor's `capabilityFeatures`. */
export function appCapabilityFeature(descriptor, capability, feature) {
  const features = descriptor?.capabilityFeatures?.[capability];
  return descriptor?.capabilities?.includes(capability) === true &&
    Array.isArray(features) && features.includes(feature);
}

/** The caller's advice for `code`; a code the app sends is never a lookup
 * into the object's prototype. */
function adviceFor(advice, code) {
  return Object.hasOwn(advice, code) ? advice[code] : undefined;
}

function validatedDescriptor(descriptor, advice) {
  if (!descriptor || typeof descriptor !== "object") {
    throw new AppControlClientError(
      "client_unavailable",
      "No connected Dure client was found. The Dure app must be running.",
      { advice: adviceFor(advice, "client_unavailable") },
    );
  }
  const port = Number(descriptor.port);
  const token = typeof descriptor.token === "string" ? descriptor.token : "";
  if (!Number.isInteger(port) || port < 1 || port > 65_535 || !token) {
    throw new AppControlClientError(
      "client_descriptor_invalid",
      "The connected Dure client descriptor is invalid.",
    );
  }
  return { ...descriptor, port, token };
}

function responseError(payload, status, advice) {
  const serverError =
    payload && typeof payload === "object" && payload.error &&
    typeof payload.error === "object"
      ? payload.error
      : null;
  const code =
    typeof serverError?.code === "string" && serverError.code
      ? serverError.code
      : "client_request_refused";
  const message =
    typeof serverError?.message === "string" && serverError.message
      ? serverError.message
      : `The Dure client request was rejected. (HTTP ${status})`;
  const error = new AppControlClientError(code, message, { advice: adviceFor(advice, code) });
  // Typed pane-action refusals carry machine guidance; keep it on the error
  // so agents read {code, retryable, nextAction} instead of prose.
  if (typeof serverError?.retryable === "boolean") {
    error.retryable = serverError.retryable;
  }
  if (typeof serverError?.nextAction === "string" && serverError.nextAction) {
    error.nextAction = serverError.nextAction;
  }
  if (serverError?.execution === "not_started") error.execution = "not_started";
  // A frontend route timeout says whether a window took the request.
  if (
    serverError?.deliveryState === "claimed" ||
    serverError?.deliveryState === "unclaimed"
  ) {
    error.deliveryState = serverError.deliveryState;
  }
  return error;
}

function requestTimeoutError() {
  return new AppControlClientError(
    "client_request_timeout",
    "The Dure client request timed out.",
  );
}

async function readBoundedResponseText(
  response,
  timeoutSignal,
  maxResponseBytes,
) {
  const declaredLength = Number(response.headers?.get?.("content-length"));
  if (Number.isFinite(declaredLength) && declaredLength > maxResponseBytes) {
    try {
      await response.body?.cancel();
    } catch {}
    throw new AppControlClientError(
      "client_response_too_large",
      "The Dure client response exceeded the size limit.",
    );
  }

  if (!response.body || typeof response.body.getReader !== "function") {
    const text = await response.text();
    if (Buffer.byteLength(text, "utf8") <= maxResponseBytes) return text;
    throw new AppControlClientError(
      "client_response_too_large",
      "The Dure client response exceeded the size limit.",
    );
  }

  const reader = response.body.getReader();
  const chunks = [];
  let byteLength = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!(value instanceof Uint8Array)) {
        throw new Error("Dure client response stream returned an invalid chunk");
      }
      byteLength += value.byteLength;
      if (byteLength > maxResponseBytes) {
        try {
          await reader.cancel();
        } catch {}
        throw new AppControlClientError(
          "client_response_too_large",
          "The Dure client response exceeded the size limit.",
        );
      }
      chunks.push(value);
    }
  } catch (error) {
    if (error instanceof AppControlClientError) throw error;
    if (timeoutSignal.aborted) throw requestTimeoutError();
    throw new AppControlClientError(
      "client_response_failed",
      "Could not read the Dure client response.",
      { cause: error },
    );
  } finally {
    reader.releaseLock();
  }

  const bytes = new Uint8Array(byteLength);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return new TextDecoder().decode(bytes);
}

/** `advice` maps a refusal or connection code to what the caller should do
 * next, for a request whose purpose the general advice does not fit. */
export async function requestAppControl({
  descriptor,
  path,
  method = "POST",
  body = {},
  fetchImpl = loopbackFetch,
  maxResponseBytes = DEFAULT_MAX_RESPONSE_BYTES,
  timeoutMs = REQUEST_TIMEOUT_MS,
  advice = {},
}) {
  const client = validatedDescriptor(descriptor, advice);
  if (typeof path !== "string" || !path.startsWith("/")) {
    throw new AppControlClientError(
      "client_request_invalid",
      "The Dure client action path is invalid.",
    );
  }
  if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 300_000) {
    throw new AppControlClientError(
      "client_request_invalid",
      "The Dure client request timeout is invalid.",
    );
  }
  if (
    !Number.isSafeInteger(maxResponseBytes) ||
    maxResponseBytes < 1 ||
    maxResponseBytes > MAX_CONFIGURED_RESPONSE_BYTES
  ) {
    throw new AppControlClientError(
      "client_request_invalid",
      "The Dure client response limit is invalid.",
    );
  }
  const timeoutSignal = AbortSignal.timeout(timeoutMs);
  let response;
  try {
    response = await fetchImpl(`http://127.0.0.1:${client.port}${path}`, {
      method,
      headers: {
        Authorization: `Bearer ${client.token}`,
        "Content-Type": "application/json",
      },
      ...(method === "GET" ? {} : { body: JSON.stringify(body) }),
      signal: timeoutSignal,
    });
  } catch (error) {
    if (timeoutSignal.aborted) throw requestTimeoutError();
    // The app writes this into its descriptor once its listener gave up.
    const listenerFailed = parseLocalApiHealth(client.localApi)?.state === "failed"
      ? " The app reported that its local API listener stopped and it gave up restarting it; dure diagnostics shows why."
      : "";
    throw new AppControlClientError(
      "client_request_failed",
      (error?.cause?.code === "ECONNREFUSED"
        ? `Dure connection refused at 127.0.0.1:${client.port} (ECONNREFUSED). Check that the selected Dure app is running.`
        : `Dure client request failed: ${error instanceof Error ? error.message : String(error)}`) +
        listenerFailed,
      { cause: error, advice: adviceFor(advice, "client_request_failed") },
    );
  }
  let text;
  try {
    text = await readBoundedResponseText(
      response,
      timeoutSignal,
      maxResponseBytes,
    );
  } catch (error) {
    if (error instanceof AppControlClientError) throw error;
    if (timeoutSignal.aborted) throw requestTimeoutError();
    throw new AppControlClientError(
      "client_response_failed",
      "Could not read the Dure client response.",
      { cause: error },
    );
  }
  let payload;
  try {
    payload = JSON.parse(text);
  } catch (error) {
    throw new AppControlClientError(
      "client_response_invalid",
      "The Dure client did not return a valid JSON response.",
      { cause: error },
    );
  }
  if (!response.ok || !payload || payload.ok !== true) {
    throw responseError(payload, response.status, advice);
  }
  return payload;
}

/** Ask the app to pin a backend profile's host keys (#2232): the keys it
 * trusts for registered host `hostId` now, as profile `profileId`'s copy,
 * where they are `fingerprints`, in order, filed under the known_hosts name
 * `name`. Resolves `{ changed, keys }`; a refusal throws with the app's code
 * and leaves the copy as it was. Only an app with `profile_pins_v1` in
 * `ssh_hosts.get_v1` takes it. */
export async function requestAppProfilePin(
  { hostId, profileId, name, fingerprints },
  { descriptor, fetchImpl } = {},
) {
  const payload = await requestAppControl({
    descriptor,
    path: "/ssh/hosts/pin",
    body: { hostId, profileId, name, fingerprints },
    fetchImpl,
    advice: APP_SSH_HOST_ADVICE,
  });
  const pin = payload.pin;
  const valid =
    typeof pin?.changed === "boolean" &&
    Array.isArray(pin.keys) &&
    pin.keys.every(
      (key) => typeof key?.keyType === "string" && typeof key.fingerprint === "string",
    );
  if (!valid) {
    throw new AppControlClientError(
      "client_response_invalid",
      "The Dure app did not say which keys it pinned.",
    );
  }
  return { changed: pin.changed, keys: pin.keys };
}

/** Ask the app that owns the SSH host registry for one registered host. The
 * answer holds `host`, and `trust` from apps with `trusted_keys_v1`, which
 * `profiles add` requires and checks; `client project add` reads only `host`. */
export async function requestAppSshHost(hostId, { descriptor, fetchImpl } = {}) {
  if (descriptor && !descriptor.capabilities?.includes(SSH_HOST_LOOKUP_CAPABILITY)) {
    throw new AppControlClientError(
      "client_capability_missing",
      `Update the running Dure app; ${SSH_HOST_LOOKUP_CAPABILITY} is required.`,
    );
  }
  const payload = await requestAppControl({
    descriptor,
    path: "/ssh/hosts/get",
    body: { hostId },
    fetchImpl,
    advice: APP_SSH_HOST_ADVICE,
  });
  if (payload.host?.id !== hostId) {
    throw new AppControlClientError(
      "client_response_invalid",
      "The Dure app returned a different SSH host than the one requested.",
    );
  }
  return payload;
}
