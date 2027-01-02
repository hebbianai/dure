import { setTimeout as sleep } from "node:timers/promises";
import {
  BACKEND_ADMISSION_REFUSALS,
  requestPastAdmission,
  withRetryNextStep,
} from "./backend-admission.mjs";
import {
  loadBackendProfiles,
  selectBackendProfile,
} from "./backend-profiles.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "./backend-ssh-references.mjs";
import { BackendTransportError, performBackendProfileRequest } from "./backend-transport.mjs";
import { backendRefusalCode } from "./backend-transport-error.mjs";

const PREFIX = "backend-profile:";

/** Bounded pauses (~7 s) covering the contention window when periodic
 * messages, wakes or `dure send` saturate request slots or SQLite writes,
 * plus an elapsed-time cap (~12 s) so slow SQLite busy timeouts stop after
 * one retry instead of stacking 5x 5-second waits. */
const ORCHESTRATION_RETRY_PAUSES_MS = [250, 1_000, 3_000, 3_000];
const ORCHESTRATION_RETRY_BUDGET_MS = 12_000;

/** Orchestration methods whose execution is read-only or idempotent by design
 * (including `events.read`, whose observations and keyed acknowledgements are
 * idempotent), so repeating them after transient store contention or a local
 * connection drop cannot duplicate an effect. */
const IDEMPOTENT_READ_METHODS = new Set([
  "agent_goal.get",
  "agent_scope.get",
  "agent_scope.history",
  "dispatch.context.get",
  "dispatch.context.get.batch",
  "dispatch.context.get.exact-session",
  "dispatch.deadline.get",
  "dispatch.session.inspect",
  "events.inspect.exact-session",
  "events.read",
  "events.read.batch",
  "events.read.route.batch",
  "interaction.get",
  "interaction.progress",
]);

const STILL_UNAVAILABLE = Object.freeze({
  adapter_busy: (seconds) =>
    `Its orchestration store stayed busy with concurrent writes for about ${seconds} s`,
  orchestration_store_unavailable: (seconds) =>
    `Its orchestration store stayed unavailable for about ${seconds} s`,
  empty_response: (seconds) =>
    `The backend closed the connection without a response for about ${seconds} s`,
  backend_transport_unavailable: (seconds) =>
    `The local backend endpoint stayed unavailable for about ${seconds} s`,
  backend_transport_generation_mismatch: (seconds) =>
    `The local backend was still switching generations after about ${seconds} s`,
});

function isBackendProfileEndpoint(endpoint) {
  return typeof endpoint === "string" && endpoint.startsWith(PREFIX);
}

export function selectedProfile(endpoint, environment) {
  if (!isBackendProfileEndpoint(endpoint)) {
    throw new Error("orchestration backend profile endpoint is invalid");
  }
  const explicitId = endpoint.slice(PREFIX.length) || undefined;
  return selectBackendProfile(loadBackendProfiles({ environment }), {
    explicitId,
    environment,
  }).profile;
}

/** Whether the backend profile an orchestration endpoint names advertises
 * `capability`. Any other endpoint, or a catalog that cannot be read, is not
 * known to; a request to it reports why it cannot be reached. */
export function orchestrationEndpointAdvertises(endpoint, capability, environment = process.env) {
  try {
    return selectedProfile(endpoint, environment).expected.capabilities.includes(capability);
  } catch {
    return false;
  }
}

function localEndpointKey(profile) {
  if (profile?.transport?.kind !== "local") return null;
  const endpoint = profile.transport.endpoint;
  return `${profile.expected?.generation ?? ""}\0${endpoint?.path ?? endpoint?.name ?? ""}`;
}

function orchestrationRetryToken(error, {
  idempotentRead,
  localProfile,
  deadlineRetries,
  sameUnavailableEndpoint,
}) {
  // Catalog rewritten concurrently before any request was sent.
  if (error?.code === "backend_profiles_config_changed") return error.code;
  const refusal = backendRefusalCode(error);
  // Pre-execution refusals: the backend ran nothing, safe for every method.
  if (BACKEND_ADMISSION_REFUSALS.has(refusal)) return refusal;
  if (localProfile && error?.code === "backend_transport_generation_mismatch") {
    return error.code;
  }
  if (!idempotentRead) return null;
  // Store busy (`adapter_busy`) can fire in post-commit wake transitions on
  // exact-session message/answer mutations, so only idempotent reads retry it
  // and other post-admission or local-socket contention.
  if (
    refusal === "orchestration_store_unavailable" &&
    error.details?.disposition === "retry_same"
  ) {
    return error.details?.reasonCode === "adapter_busy" ? "adapter_busy" : refusal;
  }
  if (
    refusal === "backend_request_deadline_exceeded" &&
    error.details?.disposition === "retry_same" &&
    deadlineRetries < 1
  ) {
    return refusal;
  }
  if (
    localProfile &&
    error?.code === "backend_transport_malformed_response" &&
    error.details?.reasonCode === "empty_response"
  ) {
    return "empty_response";
  }
  // Retry a local socket drop once on an unchanged endpoint (catching a reset
  // or instant restart), and keep retrying only if the catalog moves on.
  if (
    localProfile &&
    error?.code === "backend_transport_unavailable" &&
    !sameUnavailableEndpoint
  ) {
    return error.code;
  }
  return null;
}

function exhaustedOrchestrationRetry(error, token, pauses, elapsedMs) {
  if (!Object.hasOwn(STILL_UNAVAILABLE, token)) return undefined;
  return withRetryNextStep(error, pauses, STILL_UNAVAILABLE[token], elapsedMs);
}

function abortableSleep(signal) {
  return async (ms) => {
    try {
      await sleep(ms, undefined, { signal });
    } catch {
      throw new BackendTransportError("backend_transport_aborted");
    }
  };
}

/** The receipt of one orchestration request through the backend profile
 * `endpoint` names. Re-reads the profile catalog on each attempt so concurrent
 * catalog updates or local backend generation switches recover cleanly.
 * Pre-execution refusals (`backend_busy`, `recovering`, local generation
 * switch) retry for all methods; store contention (`adapter_busy`), a single
 * backend deadline exceedance, and empty or interrupted local socket replies
 * retry only for idempotent read methods. */
export async function requestOrchestrationThroughBackendProfile(
  endpoint,
  request,
  {
    environment = process.env,
    performRequest = performBackendProfileRequest,
    pause,
    clock,
    signal,
  } = {},
) {
  const idempotentRead = IDEMPOTENT_READ_METHODS.has(request?.method);
  const wait = pause ?? (signal ? abortableSleep(signal) : undefined);
  let lastProfile;
  let lastUnavailableEndpoint = null;
  let deadlineRetries = 0;
  const response = await requestPastAdmission(() => {
    lastProfile = undefined;
    const profile = selectedProfile(endpoint, environment);
    lastProfile = profile;
    return performRequest(
      profile,
      {
        operation: "orchestration.invoke",
        body: request,
        requiredCapabilities: ["orchestration.invoke",
          ...(["agent_scope.get", "agent_scope.history"].includes(request.method) ? ["agent_scope.v1"] : []),
          ...(["dispatch.deadline.set", "dispatch.deadline.get"].includes(request.method) ? ["orchestration.dispatch.deadline_v1"] : []),
          ...(request.method === "interaction.progress" ? ["orchestration.interaction.progress_v1"] : []),
        ],
      },
      {
        maxResponseBytes: 2 * 1024 * 1024,
        resolveSshReferences: (references) =>
          resolveBackendSshReferencesFromEnvironment(references, environment),
        signal,
      },
    );
  }, {
    pauses: ORCHESTRATION_RETRY_PAUSES_MS,
    budgetMs: ORCHESTRATION_RETRY_BUDGET_MS,
    ...(wait ? { pause: wait } : {}),
    ...(clock ? { clock } : {}),
    canRetry: () => !signal?.aborted,
    retryable: (error) => {
      const endpointKey = localEndpointKey(lastProfile);
      const token = orchestrationRetryToken(error, {
        idempotentRead,
        localProfile: lastProfile?.transport?.kind === "local",
        deadlineRetries,
        sameUnavailableEndpoint:
          endpointKey !== null && endpointKey === lastUnavailableEndpoint,
      });
      if (token === "backend_request_deadline_exceeded") deadlineRetries += 1;
      lastUnavailableEndpoint =
        token === "backend_transport_unavailable" ? endpointKey : null;
      return token;
    },
    onExhausted: exhaustedOrchestrationRetry,
  });
  return response.result;
}
