export { loadSessionClientProjection } from "./client-registry.mjs";
import {
  backendReleaseCurrency,
  backendReleaseNotice,
  observeBackendRelease,
} from "./backend-release.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { runBoundedCommand } from "./bounded-command.mjs";
import { exactKeys, record } from "./contracts/wire-validation.mjs";
import { formatDuration } from "./hub-run-records.mjs";
import {
  findAgentPane,
  parseClientPresentation,
} from "./client-presentation-state.mjs";
import { readRecoveryWaits } from "./recovery-waits.mjs";
import { supportsHmuxCapability } from "./runtime-diagnostics.mjs";
import {
  HMUX_SESSION_PAGINATION_CAPABILITY, SESSION_PAGINATION_CAPABILITY,
  compareSessionIdentities, parseSessionCursor, sessionCursor,
} from "./session-cursor.mjs";
import {
  GENERATION_FIELDS,
  SESSION_QUERY_SCHEMA_VERSION,
  boundedString,
  decimal,
  isSignedOut,
  projectSession,
  projectedGeneration,
  sameGeneration,
} from "./session-runtime-projection.mjs";

export { SESSION_QUERY_SCHEMA_VERSION } from "./session-runtime-projection.mjs";
const DEFAULT_SESSION_QUERY_DEADLINE_MS = 2_500;
const MAX_SESSION_QUERY_DEADLINE_MS = 10_000;
const DEFAULT_SESSION_PROBE_BUDGET_MS = 1_000;
const MAX_SESSION_QUERY_ITEMS = 128;
export const MAX_SESSION_QUERY_OUTPUT_BYTES = 1024 * 1024;
const MAX_HMUX_SESSION_CATALOG_BYTES = 960 * 1024;
const BOUNDED_BACKEND_SESSION_CATALOG_CAPABILITY =
  "sessions.list.bounded_catalog_v1";
const BOUNDED_HMUX_SESSION_CATALOG_CAPABILITY =
  "bounded_session_catalog_query_v1";
// Optional Host observations a probe-batch receipt carries, each behind its
// own Hmux capability and flag: receipt readers refuse keys they did not
// request, so a Hmux without the capability is never asked for them.
const PROBE_RECEIPT_PROJECTIONS = Object.freeze([
  { capability: "exact_session_probe_runtime_state_v1", flag: "--include-runtime-state",
    keys: ["outputSequence", "agentRuntimeState"] },
  { capability: "exact_session_probe_working_directory_v1", flag: "--include-working-directory",
    keys: ["outputSequence", "workingDirectory"] },
  { capability: "exact_session_probe_semantic_idle_v1", flag: "--include-semantic-idle",
    keys: ["semanticIdleMs"] },
  { capability: "exact_session_probe_process_load_v1", flag: "--include-process-load",
    keys: ["processLoad"] },
]);
// What each optional receipt key must hold. All of them describe a healthy
// exact generation; runtime facts are fenced by its output sequence.
const PROBE_RECEIPT_KEY_VALID = Object.freeze({
  outputSequence: (receipt) => decimal(receipt.outputSequence),
  agentRuntimeState: (receipt) => decimal(receipt.outputSequence),
  workingDirectory: (receipt) => decimal(receipt.outputSequence),
  semanticIdleMs: (receipt) => decimal(receipt.semanticIdleMs),
  processLoad: (receipt) => record(receipt.processLoad),
});
const HMUX_CAPABILITY_OUTPUT_BYTES = 64 * 1024;
const LOCAL_HMUX_PROBE_PROCESS_GRACE_MS = 100;
const MAX_SESSION_QUERY_TRANSPORT_BYTES =
  MAX_SESSION_QUERY_OUTPUT_BYTES + 64 * 1024;

function matchingBinding(
  binding,
  sessionId,
  workspaceId,
  bindingSource,
  bindingHostId,
) {
  return (
    record(binding) &&
    binding.runtime === "hmux_managed_v1" &&
    binding.source === bindingSource &&
    binding.hostId === bindingHostId &&
    binding.sessionId === sessionId &&
    binding.workspaceId === workspaceId
  );
}

function bindingIdentity(binding, bindingSource, bindingHostId) {
  if (
    !record(binding) ||
    binding.source !== bindingSource ||
    binding.hostId !== bindingHostId ||
    !boundedString(binding.workspaceId) ||
    !boundedString(binding.sessionId)
  ) {
    return null;
  }
  return `${binding.workspaceId}\u0000${binding.sessionId}`;
}

function currentClientBindingTargets(registry, bindingSource, bindingHostId) {
  const targets = new Map();
  const add = (binding) => {
    const identity = bindingIdentity(binding, bindingSource, bindingHostId);
    if (!identity || targets.has(identity)) return;
    targets.set(identity, {
      sessionId: binding.sessionId,
      workspaceId: binding.workspaceId,
    });
  };
  for (const agent of registry.agents ?? []) add(agent?.runtimeBinding);
  const spaces = registry.clientPresentation?.spaces;
  if (Array.isArray(spaces)) {
    for (const space of spaces) {
      if (!Array.isArray(space?.panes)) continue;
      for (const pane of space.panes) add(pane?.binding);
    }
  }
  return [...targets.values()]
    .sort((left, right) => {
      const leftKey = `${left.workspaceId}\u0000${left.sessionId}`;
      const rightKey = `${right.workspaceId}\u0000${right.sessionId}`;
      return leftKey < rightKey ? -1 : leftKey > rightKey ? 1 : 0;
    });
}

function sessionIdentity(session) {
  const workspaceId = session.workspaceId ?? session.workspace_id;
  const sessionId = session.sessionId ?? session.session_id;
  return boundedString(workspaceId) && boundedString(sessionId)
    ? `${workspaceId}\u0000${sessionId}`
    : null;
}

function prioritizeCurrentClientBindings(
  sessions,
  registry,
  bindingSource,
  bindingHostId,
) {
  const identities = new Set(
    currentClientBindingTargets(registry, bindingSource, bindingHostId).map(
      ({ workspaceId, sessionId }) => `${workspaceId}\u0000${sessionId}`,
    ),
  );
  if (identities.size === 0) return sessions;
  const current = [];
  const remaining = [];
  for (const session of sessions) {
    const identity = sessionIdentity(session);
    (identities.has(identity) ? current : remaining).push(session);
  }
  return [...current, ...remaining];
}

function exactBindingGeneration(binding, generation) {
  for (const candidate of [
    binding?.conversationIdentity,
    binding?.stopFence,
    binding,
  ]) {
    const projected = projectedGeneration(candidate);
    if (projected && sameGeneration(generation, projected)) return true;
  }
  return false;
}

function clientAgentProjection(agent, presentation) {
  const id = boundedString(agent.id) ? agent.id : null;
  const candidate = findAgentPane(presentation, id);
  const binding = agent.runtimeBinding;
  const pane = candidate && matchingBinding(
    candidate.binding,
    binding.sessionId,
    binding.workspaceId,
    binding.source,
    binding.hostId,
  )
    ? candidate
    : null;
  return {
    id,
    name: boundedString(agent.name) ? agent.name : null,
    displayName: boundedString(agent.displayName) ? agent.displayName : null,
    accountReference: agent.executionProfile?.kind === "provider_default" ? "provider_default" :
      [agent.executionProfile?.reference_id, agent.credentialId, agent.accountId, agent.runtimeBinding?.credentialId]
        .find((value) => boundedString(value)) ?? null,
    project: boundedString(agent.project) ? agent.project : null,
    pane: pane
      ? { id: pane.id, state: "observed" }
      : { id: null, state: "unavailable" },
  };
}

function clientProjection(
  registry,
  presentation,
  sessionId,
  workspaceId,
  generation,
  exactRuntimeGeneration,
  observedAtMs,
  bindingSource,
  bindingHostId,
) {
  const source = {
    clientId: registry.clientId,
    observedAtMs: registry.updatedAtMs,
    sourceAgeMs:
      Number.isSafeInteger(registry.updatedAtMs) && registry.updatedAtMs >= 0
        ? Math.max(0, observedAtMs - registry.updatedAtMs)
        : null,
  };
  if (registry.state !== "available") {
    return { state: registry.state, ...source, agents: [] };
  }
  const candidates = registry.agents.filter((agent) =>
    matchingBinding(
      agent.runtimeBinding,
      sessionId,
      workspaceId,
      bindingSource,
      bindingHostId,
    ),
  );
  if (candidates.length === 0) {
    return { state: "absent", ...source, agents: [] };
  }
  if (!exactRuntimeGeneration) {
    return {
      state: "runtime_unknown",
      ...source,
      agents: candidates.slice(0, 8).map(
        (agent) => clientAgentProjection(agent, presentation),
      ),
    };
  }
  const exact = candidates.filter((agent) =>
    exactBindingGeneration(agent.runtimeBinding, generation),
  );
  if (exact.length === 0) {
    return {
      state: "stale",
      ...source,
      agents: candidates.slice(0, 8).map(
        (agent) => clientAgentProjection(agent, presentation),
      ),
    };
  }
  return {
    state: exact.length === 1 ? "current" : "ambiguous",
    ...source,
    agents: exact.slice(0, 8).map(
      (agent) => clientAgentProjection(agent, presentation),
    ),
  };
}

function boundedMilliseconds(value, fallback, minimum = 1) {
  if (!Number.isSafeInteger(value)) return fallback;
  return Math.min(MAX_SESSION_QUERY_DEADLINE_MS, Math.max(minimum, value));
}

function validRequestedMilliseconds(value, minimum) {
  return (
    Number.isSafeInteger(value) &&
    value >= minimum &&
    value <= MAX_SESSION_QUERY_DEADLINE_MS
  );
}

function commandErrorCode(result) {
  if (result.kind === "timeout" || result.kind === "aborted") {
    return "hmux_session_query_timeout";
  }
  if (result.kind === "output_limit") return "hmux_session_query_output_limit";
  if (result.kind === "unavailable") return "hmux_session_query_unavailable";
  return "hmux_session_query_failed";
}

function errorReport(
  action,
  code,
  observedAtMs,
  durationMs,
  limits,
  detail = {},
  sourceKind = "local_hmux",
) {
  return {
    schemaVersion: SESSION_QUERY_SCHEMA_VERSION,
    apiVersion: "dure.sessions/v1",
    kind: "dure.sessions.error",
    action,
    complete: false,
    partial: false,
    observedAtMs,
    durationMs,
    source: { kind: sourceKind, appDaemonRequired: false },
    limits,
    error: { code, ...detail },
  };
}

function parsePayload(result, action) {
  let payload;
  try {
    payload = JSON.parse(result.stdout || "");
  } catch {
    return { error: "hmux_session_payload_invalid" };
  }
  if (action === "list") {
    if (record(payload) && payload.complete === false) {
      return { error: "hmux_session_census_incomplete" };
    }
    if (
      !exactKeys(
        payload,
        new Set([
          "schemaVersion",
          "complete",
          "prioritizedItems",
          "sessions",
          "truncation",
        ]),
      ) ||
      payload.schemaVersion !== SESSION_QUERY_SCHEMA_VERSION ||
      payload.complete !== true ||
      !Array.isArray(payload.sessions) ||
      payload.sessions.length > MAX_SESSION_QUERY_ITEMS ||
      !Number.isSafeInteger(payload.prioritizedItems) ||
      payload.prioritizedItems < 0 ||
      payload.prioritizedItems > payload.sessions.length ||
      !record(payload.truncation) ||
      !exactKeys(payload.truncation, new Set(["items", "omittedCount"])) ||
      typeof payload.truncation.items !== "boolean" ||
      !Number.isSafeInteger(payload.truncation.omittedCount) ||
      payload.truncation.omittedCount < 0 ||
      payload.truncation.items !== (payload.truncation.omittedCount > 0)
    ) {
      return { error: "hmux_session_payload_invalid" };
    }
    return {
      sessions: payload.sessions,
      omittedCount: payload.truncation.omittedCount,
    };
  }
  return record(payload)
    ? { sessions: [payload] }
    : { error: "hmux_session_payload_invalid" };
}

const PROBE_LIVENESS_BY_STATUS = new Map([
  ["healthy", "alive"],
  ["stale_transport", "dead"],
  ["incompatible_protocol", "dead"],
  ["exited", "dead"],
  ["not_found", "dead"],
  ["generation_changed", "unknown"],
  ["lookup_failed", "unknown"],
  ["unprobed", "unknown"],
]);
const PROBE_STATUSES_WITH_GENERATION = new Set([
  "healthy",
  "stale_transport",
  "incompatible_protocol",
  "exited",
  "generation_changed",
]);

/** Optional receipt keys exist only when their flag was requested; any other key is refused. */
function parseProbeBatchPayload(result, targets, projections) {
  const optional = new Set(projections.flatMap((projection) => projection.keys));
  let payload;
  try {
    payload = JSON.parse(result.stdout || "");
  } catch {
    return null;
  }
  if (
    !exactKeys(payload, new Set(["schemaVersion", "complete", "results"])) ||
    payload.schemaVersion !== 1 ||
    typeof payload.complete !== "boolean" ||
    !Array.isArray(payload.results) ||
    payload.results.length !== targets.length
  ) {
    return null;
  }
  const allowed = new Set([
    "sessionId",
    "workspaceId",
    "liveness",
    "status",
    "errorCode",
    ...optional,
    ...GENERATION_FIELDS.map(([field]) => field),
  ]);
  for (let index = 0; index < payload.results.length; index += 1) {
    const receipt = payload.results[index];
    const target = targets[index];
    if (
      !record(receipt) ||
      Object.keys(receipt).some((key) => !allowed.has(key)) ||
      receipt.sessionId !== target.sessionId ||
      receipt.workspaceId !== target.workspaceId ||
      PROBE_LIVENESS_BY_STATUS.get(receipt.status) !== receipt.liveness ||
      (receipt.errorCode !== undefined && !boundedString(receipt.errorCode, 256))
    ) {
      return null;
    }
    const withGeneration = PROBE_STATUSES_WITH_GENERATION.has(receipt.status);
    if ([...optional].some((key) => receipt[key] !== undefined &&
      (receipt.status !== "healthy" || !PROBE_RECEIPT_KEY_VALID[key](receipt)))) {
      return null;
    }
    if (
      GENERATION_FIELDS.some(
        ([field]) =>
          withGeneration
            ? !boundedString(receipt[field], 256)
            : receipt[field] !== undefined,
      )
    ) {
      return null;
    }
  }
  if (
    payload.complete !==
    payload.results.every((receipt) => receipt.liveness !== "unknown")
  ) {
    return null;
  }
  return payload.results;
}

function probeGenerationMatches(session, receipt) {
  return GENERATION_FIELDS.every(
    ([projected, source]) => session[source] === receipt[projected],
  );
}

function applyProbeReceipt(session, receipt) {
  const status =
    PROBE_STATUSES_WITH_GENERATION.has(receipt.status) &&
    !probeGenerationMatches(session, receipt)
      ? "generation_changed"
      : receipt.status;
  const health =
    status === "not_found" || status === "generation_changed"
      ? "generation_changed"
      : status === "lookup_failed" || status === "unprobed"
        ? "unprobed"
        : status;
  const effectiveLifecycle =
    health === "healthy"
      ? "ready"
      : health === "stale_transport" || health === "generation_changed"
        ? "stale"
        : health === "incompatible_protocol"
          ? "incompatible"
          : health;
  return {
    ...session,
    effectiveLifecycle,
    health,
    // Runtime facts and their output fence must come from the same exact Host
    // observation, never from the earlier no-probe catalog snapshot.
    agentRuntimeState: health === "healthy" ? receipt.agentRuntimeState ?? null : null,
    semanticIdleMs: health === "healthy" ? receipt.semanticIdleMs ?? null : null,
    processLoad: health === "healthy" ? receipt.processLoad ?? null : null,
    ...(health === "healthy" && receipt.workingDirectory !== undefined
      ? { workingDirectory: receipt.workingDirectory }
      : {}),
    ...(health === "healthy" && receipt.outputSequence !== undefined
      ? { output_seq: receipt.outputSequence }
      : {}),
  };
}

function parseBackendPayload(result, action) {
  if (action === "list") {
    const allowed = new Set([
      "schemaVersion",
      "complete",
      "sessions",
      "truncation",
    ]);
    if (
      !record(result) ||
      Object.keys(result).some((key) => !allowed.has(key)) ||
      result.schemaVersion !== SESSION_QUERY_SCHEMA_VERSION ||
      result.complete !== true ||
      !Array.isArray(result.sessions) ||
      result.sessions.length > MAX_SESSION_QUERY_ITEMS
    ) {
      return { error: "dure_session_backend_payload_invalid" };
    }
    if (result.truncation === undefined) {
      return { sessions: result.sessions, omittedCount: 0 };
    }
    if (
      !record(result.truncation) ||
      !exactKeys(result.truncation, new Set(["items", "omittedCount"])) ||
      result.truncation.items !== true ||
      !Number.isSafeInteger(result.truncation.omittedCount) ||
      result.truncation.omittedCount < 1
    ) {
      return { error: "dure_session_backend_payload_invalid" };
    }
    return {
      sessions: result.sessions,
      omittedCount: result.truncation.omittedCount,
    };
  }
  if (
    !exactKeys(result, new Set(["schemaVersion", "session"])) ||
    result.schemaVersion !== SESSION_QUERY_SCHEMA_VERSION ||
    !record(result.session)
  ) {
    return { error: "dure_session_backend_payload_invalid" };
  }
  return { sessions: [result.session] };
}

function backendErrorReport(action, error, profile, startedAt, limits) {
  const observedAtMs = Date.now();
  const { code, ...detail } = backendRequestFailure(error, profile);
  return errorReport(
    action,
    code,
    observedAtMs,
    Math.max(0, observedAtMs - startedAt),
    limits,
    {
      ...(profile ? { profileId: profile.id } : {}),
      ...detail,
    },
    "backend_profile",
  );
}

export async function collectSessionQuery({
  action,
  hmuxCommand = "hmux",
  sessionId,
  workspaceId,
  cursor,
  registry = { state: "absent", clientId: null, updatedAtMs: null, agents: [] },
  deadlineMs = DEFAULT_SESSION_QUERY_DEADLINE_MS,
  probeBudgetMs = DEFAULT_SESSION_PROBE_BUDGET_MS,
  backend = null,
  execute = runBoundedCommand,
  requestBackend = performBackendProfileRequest,
  signal,
} = {}) {
  if (
    !validRequestedMilliseconds(deadlineMs, 1) ||
    !validRequestedMilliseconds(probeBudgetMs, 0)
  ) {
    const limits = {
      deadlineMs: DEFAULT_SESSION_QUERY_DEADLINE_MS,
      probeBudgetMs: DEFAULT_SESSION_PROBE_BUDGET_MS,
      maxItems: MAX_SESSION_QUERY_ITEMS,
      maxOutputBytes: MAX_SESSION_QUERY_OUTPUT_BYTES,
    };
    return errorReport(action, "dure_session_query_invalid", Date.now(), 0, limits);
  }
  const deadline = boundedMilliseconds(deadlineMs, DEFAULT_SESSION_QUERY_DEADLINE_MS);
  const probeBudget = Math.min(
    deadline,
    boundedMilliseconds(probeBudgetMs, DEFAULT_SESSION_PROBE_BUDGET_MS, 0),
  );
  const limits = {
    deadlineMs: deadline,
    probeBudgetMs: probeBudget,
    maxItems: MAX_SESSION_QUERY_ITEMS,
    maxOutputBytes: MAX_SESSION_QUERY_OUTPUT_BYTES,
  };
  const startedAt = Date.now();
  let page;
  try {
    page = parseSessionCursor(cursor);
  } catch {
    return errorReport(action, "dure_session_cursor_invalid", Date.now(), 0, limits);
  }
  if (
    !["list", "show"].includes(action) ||
    (action === "show" && !boundedString(sessionId)) ||
    (action !== "list" && page !== undefined) ||
    (workspaceId !== undefined && !boundedString(workspaceId))
  ) {
    return errorReport(action, "dure_session_query_invalid", Date.now(), 0, limits);
  }
  if (action === "show" && sessionId.startsWith("pane-")) {
    return errorReport(action, "dure_session_pane_id_unsupported", Date.now(), 0, limits, {
      message: "inspect expects a Session ID, not a pane ID. Use client pane state for the mounted pane, or client observe to find its session/workspace binding. Keep the binding's backend when inspecting a remote session.",
      recovery: ["dure", "client", "pane", "state", sessionId, "--json"],
      discover: ["dure", "client", "observe", "--json"],
    });
  }
  let parsed;
  let source;
  let bindingSource = "local";
  let bindingHostId = "local";
  let probeProjections = [];
  if (backend) {
    const profile = backend.profile;
    if (backend.error || !profile) {
      return backendErrorReport(
        action,
        backend.error,
        profile,
        startedAt,
        limits,
      );
    }
    let response;
    try {
      const boundedCatalog =
        profile.expected?.capabilities?.includes(
          BOUNDED_BACKEND_SESSION_CATALOG_CAPABILITY,
        ) === true;
      const prioritized = boundedCatalog && !page
        ? currentClientBindingTargets(
            registry,
            profile.transport.kind === "ssh" ? "ssh" : "local",
            profile.transport.kind === "ssh" ? profile.id : "local",
          ).slice(0, MAX_SESSION_QUERY_ITEMS)
        : [];
      response = await requestBackend(
        profile,
        {
          body:
            action === "list"
              ? {
                  schemaVersion: SESSION_QUERY_SCHEMA_VERSION,
                  probeBudgetMs: probeBudget,
                  maxItems: MAX_SESSION_QUERY_ITEMS,
                  ...(boundedCatalog ? { prioritized } : {}),
                  ...(page ? { page } : {}),
                }
              : {
                  schemaVersion: SESSION_QUERY_SCHEMA_VERSION,
                  sessionId,
                  ...(workspaceId === undefined ? {} : { workspaceId }),
                },
          operation: `sessions.${action}`,
          requiredCapabilities: [`sessions.${action}`, ...(page ? [SESSION_PAGINATION_CAPABILITY] : [])],
        },
        {
          ...backend.transportOptions,
          ...(signal ? { signal } : {}),
          deadlineMs: deadline,
          maxResponseBytes: MAX_SESSION_QUERY_TRANSPORT_BYTES,
        },
      );
    } catch (error) {
      return backendErrorReport(action, error, profile, startedAt, limits);
    }
    parsed = parseBackendPayload(response.result, action);
    source = {
      kind: "backend_profile",
      appDaemonRequired: false,
      profileId: profile.id,
      transport: profile.transport.kind,
      backend: response.backend,
    };
    bindingSource = profile.transport.kind === "ssh" ? "ssh" : "local";
    bindingHostId = profile.transport.kind === "ssh" ? profile.id : "local";
  } else {
    const prioritized =
      action === "list" && !page
        ? currentClientBindingTargets(
            registry,
            bindingSource,
            bindingHostId,
          ).slice(0, MAX_SESSION_QUERY_ITEMS)
        : [];
    if (action === "list") {
      const capability = await execute(
        [hmuxCommand, "capabilities", "--json"],
        {
          timeoutMs: deadline,
          maxCaptureBytes: HMUX_CAPABILITY_OUTPUT_BYTES,
          signal,
        },
      );
      const capabilityObservedAtMs = Date.now();
      const capabilityDurationMs = Math.max(
        0,
        capabilityObservedAtMs - startedAt,
      );
      if (capability.kind !== "success") {
        return errorReport(
          action,
          commandErrorCode(capability),
          capabilityObservedAtMs,
          capabilityDurationMs,
          limits,
        );
      }
      let manifest;
      try {
        manifest = JSON.parse(capability.stdout || "");
      } catch {}
      if (
        !supportsHmuxCapability(
          manifest,
          BOUNDED_HMUX_SESSION_CATALOG_CAPABILITY,
        )
      ) {
        return errorReport(
          action,
          "dure_session_hmux_incompatible",
          capabilityObservedAtMs,
          capabilityDurationMs,
          limits,
          { capability: BOUNDED_HMUX_SESSION_CATALOG_CAPABILITY },
        );
      }
      if (page && !supportsHmuxCapability(manifest, HMUX_SESSION_PAGINATION_CAPABILITY)) {
        return errorReport(action, "dure_session_hmux_incompatible", capabilityObservedAtMs,
          capabilityDurationMs, limits, { capability: HMUX_SESSION_PAGINATION_CAPABILITY });
      }
      probeProjections = PROBE_RECEIPT_PROJECTIONS.filter((projection) =>
        supportsHmuxCapability(manifest, projection.capability));
    }
    const argv =
      action === "list"
        ? [
            hmuxCommand,
            "--json",
            "session",
            "list",
            "--no-probe",
            "--catalog-query-json",
            JSON.stringify({
              schemaVersion: SESSION_QUERY_SCHEMA_VERSION,
              maxItems: MAX_SESSION_QUERY_ITEMS,
              maxOutputBytes: MAX_HMUX_SESSION_CATALOG_BYTES,
              prioritized,
              ...(page ? { page } : {}),
            }),
          ]
        : [hmuxCommand, "--json", "session", "show", sessionId];
    if (action === "show" && workspaceId !== undefined) {
      argv.push("--workspace", workspaceId);
    }
    let commandTimeoutMs = deadline;
    if (action === "list") {
      commandTimeoutMs = Math.max(
        0,
        deadline - Math.max(0, Date.now() - startedAt),
      );
      if (commandTimeoutMs === 0) {
        return errorReport(
          action,
          "hmux_session_query_timeout",
          Date.now(),
          Math.max(0, Date.now() - startedAt),
          limits,
        );
      }
    }
    const result = await execute(argv, {
      timeoutMs: commandTimeoutMs,
      maxCaptureBytes: MAX_SESSION_QUERY_OUTPUT_BYTES,
      signal,
    });
    const observedAtMs = Date.now();
    const durationMs = Math.max(0, observedAtMs - startedAt);
    if (result.kind !== "success") {
      return errorReport(
        action,
        commandErrorCode(result),
        observedAtMs,
        durationMs,
        limits,
      );
    }
    parsed = parsePayload(result, action);
    source = { kind: "local_hmux", appDaemonRequired: false };
    if (action === "list" && !parsed.error) {
      const prioritized = page ? parsed.sessions : prioritizeCurrentClientBindings(
        parsed.sessions,
        registry,
        bindingSource,
        bindingHostId,
      );
      const identities = prioritized.map(sessionIdentity);
      if (
        identities.some((identity) => identity === null) ||
        new Set(identities).size !== identities.length
      ) {
        parsed = { error: "hmux_session_payload_invalid" };
      } else {
        const selected = prioritized.slice(0, MAX_SESSION_QUERY_ITEMS);
        const targets = selected.map((session) => ({
          sessionId: session.session_id,
          workspaceId: session.workspace_id,
        }));
        const remainingMs = Math.max(0, deadline - durationMs);
        const probeWindowMs = Math.min(
          probeBudget,
          Math.max(0, remainingMs - LOCAL_HMUX_PROBE_PROCESS_GRACE_MS),
        );
        if (targets.length > 0 && probeWindowMs > 0) {
          const batchResult = await execute(
            [
              hmuxCommand,
              "--json",
              "session",
              "probe-batch",
              "--targets-json",
              JSON.stringify(targets),
              "--probe-budget-ms",
              String(probeWindowMs),
              ...probeProjections.map((projection) => projection.flag),
            ],
            {
              timeoutMs: Math.max(1, remainingMs),
              maxCaptureBytes: MAX_SESSION_QUERY_OUTPUT_BYTES,
              signal,
            },
          );
          if (batchResult.kind !== "success") {
            parsed = { ...parsed, sessions: prioritized };
          } else {
            const receipts = parseProbeBatchPayload(batchResult, targets, probeProjections);
            if (!receipts) {
              parsed = { ...parsed, sessions: prioritized };
            } else {
              parsed = {
                ...parsed,
                sessions: [
                  ...selected.map((session, index) =>
                    applyProbeReceipt(session, receipts[index]),
                  ),
                  ...prioritized.slice(MAX_SESSION_QUERY_ITEMS),
                ],
              };
            }
          }
        } else {
          parsed = { ...parsed, sessions: prioritized };
        }
      }
    }
  }
  const observedAtMs = Date.now();
  const durationMs = Math.max(0, observedAtMs - startedAt);
  if (parsed.error) {
    return errorReport(
      action,
      parsed.error,
      observedAtMs,
      durationMs,
      limits,
      backend?.profile ? { profileId: backend.profile.id } : {},
      source.kind,
    );
  }
  const presentation = parseClientPresentation(registry.clientPresentation);
  const projected = parsed.sessions.map((session) => {
    const result = projectSession(session, observedAtMs);
    if (result) {
      result.clientProjection = clientProjection(
        registry,
        presentation,
        result.sessionId,
        result.workspaceId,
        result.runtime.generation,
        result.liveness.exactGeneration,
        observedAtMs,
        bindingSource,
        bindingHostId,
      );
    }
    return result;
  });
  if (projected.some((session) => session === null)) {
    return errorReport(
      action,
      "hmux_session_payload_invalid",
      observedAtMs,
      durationMs,
      limits,
      {
        itemIndex: projected.indexOf(null),
        ...(backend?.profile ? { profileId: backend.profile.id } : {}),
      },
      source.kind,
    );
  }
  if (
    action === "show" &&
    (projected.length !== 1 ||
      projected[0].sessionId !== sessionId ||
      (workspaceId !== undefined && projected[0].workspaceId !== workspaceId))
  ) {
    return errorReport(
      action,
      "dure_session_query_identity_mismatch",
      observedAtMs,
      durationMs,
      limits,
      backend?.profile ? { profileId: backend.profile.id } : {},
      source.kind,
    );
  }
  if (page && (
    (parsed.omittedCount > 0 && projected.length === 0) ||
    projected.some((session, index) => {
      const previous = index === 0 ? page.after : projected[index - 1];
      return previous && compareSessionIdentities(session, previous) <= 0;
    })
  )) {
    return errorReport(action, "dure_session_page_invalid", observedAtMs, durationMs, limits);
  }
  const prioritized = page ? projected : prioritizeCurrentClientBindings(
    projected,
    registry,
    bindingSource,
    bindingHostId,
  );
  const omittedCount =
    (parsed.omittedCount ?? 0) +
    Math.max(0, prioritized.length - MAX_SESSION_QUERY_ITEMS);
  const sessions = prioritized.slice(0, MAX_SESSION_QUERY_ITEMS);
  const observationIncomplete = sessions.some(
    (session) => session.liveness.health === "unprobed",
  );
  const base = {
    schemaVersion: SESSION_QUERY_SCHEMA_VERSION,
    apiVersion: "dure.sessions/v1",
    kind: `dure.sessions.${action}`,
    complete: true,
    inventoryComplete: omittedCount === 0,
    observationComplete: !observationIncomplete,
    partial: omittedCount > 0 || observationIncomplete,
    observedAtMs,
    durationMs,
    source,
    limits,
    truncation: { items: omittedCount > 0, omittedCount },
    ...(page ? { pagination: {
      nextCursor: omittedCount > 0 ? sessionCursor(sessions.at(-1)) : null,
      consistency: "live",
    } } : {}),
  };
  const report = action === "list"
    ? { ...base, sessions }
    : { ...base, session: sessions[0] };
  if (Buffer.byteLength(JSON.stringify(report), "utf8") > MAX_SESSION_QUERY_OUTPUT_BYTES) {
    return errorReport(
      action,
      "dure_session_query_output_limit",
      observedAtMs,
      durationMs,
      limits,
      backend?.profile ? { profileId: backend.profile.id } : {},
      source.kind,
    );
  }
  return report;
}

const MAX_ALIVE_SESSION_QUERY_PAGES = 16;

/** Filters the whole census, not only its first bounded page. After a restart
 * or account switch an exited predecessor keeps the first page's client-binding
 * priority while its live successor can sort past the cut-off, so filtering one
 * truncated page would hide exactly the Session to find. */
export async function collectFilteredSessionQuery(options, keep, collect = collectSessionQuery) {
  const first = await collect({ ...options, action: "list" });
  if (first.kind !== "dure.sessions.list") return first;
  if (options.cursor !== undefined || first.inventoryComplete) {
    return { ...first, sessions: first.sessions.filter(keep) };
  }
  const startedAt = Date.now();
  const sessions = new Map();
  const add = (page) => {
    for (const session of page.sessions.filter(keep)) {
      const key = `${session.workspaceId}\u0000${session.sessionId}`;
      if (!sessions.has(key)) sessions.set(key, session);
    }
  };
  add(first);
  let observationComplete = first.observationComplete;
  let cursor = "start";
  let last = first;
  for (let pages = 0; cursor && pages < MAX_ALIVE_SESSION_QUERY_PAGES; pages += 1) {
    const page = await collect({ ...options, action: "list", cursor });
    // An older Hmux or backend without pagination keeps the first page's
    // explicit truncation instead of failing the whole listing.
    if (page.kind !== "dure.sessions.list") break;
    add(page);
    observationComplete &&= page.observationComplete;
    last = page;
    cursor = page.pagination?.nextCursor ?? null;
  }
  const inventoryComplete = last !== first && cursor === null;
  const omittedCount = inventoryComplete ? 0 : Math.max(1, last.truncation.omittedCount);
  return {
    ...first,
    inventoryComplete,
    observationComplete,
    partial: !inventoryComplete || !observationComplete,
    durationMs: first.durationMs + Math.max(0, Date.now() - startedAt),
    truncation: { items: !inventoryComplete, omittedCount },
    ...(inventoryComplete || last === first
      ? {}
      : { pagination: { nextCursor: cursor, consistency: "live" } }),
    sessions: [...sessions.values()],
  };
}

export function collectAliveSessionQuery(options, collect = collectSessionQuery) {
  return collectFilteredSessionQuery(
    options,
    (session) => session.liveness.state === "alive",
    collect,
  );
}

/** Each row's Agents whose recovery continues them by itself after a usage
 * limit resets, as the backend that owns the listing reports them: a backend
 * listing uses its own list, and a Hmux listing of this machine the managed
 * local backend's (`localBackend`). `recoveryWaits` is null when that backend
 * cannot say. The list is read alongside the listing, within its deadline. */
export function withRecoveryWaits(collect, {
  localBackend = null,
  readWaits = readRecoveryWaits,
} = {}) {
  return async (query) => {
    const [report, waits] = await Promise.all([
      collect(query),
      readWaits(query.backend ?? localBackend, {
        requestBackend: query.requestBackend,
        deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
        signal: query.signal,
      }),
    ]);
    const attach = (session) => ({
      ...session,
      recoveryWaits: waits && waits.filter((wait) =>
        session.clientProjection.agents.some((agent) => agent.id === wait.agentId)),
    });
    if (report.kind === "dure.sessions.list") {
      return { ...report, sessions: report.sessions.map(attach) };
    }
    return report.kind === "dure.sessions.show"
      ? { ...report, session: attach(report.session) }
      : report;
  };
}

/** A listing also says how current its backend's release is (#1133), read
 * alongside the listing within its deadline. Like recovery waits, a Hmux
 * listing of this machine asks the managed local backend. */
export function withBackendRelease(collect, {
  clientVersion,
  localBackend = null,
  observe = observeBackendRelease,
} = {}) {
  return async (query) => {
    const backend = query.backend
      ? (query.backend.profile ? query.backend : null)
      : localBackend;
    if (query.action !== "list" || !backend) return collect(query);
    const [report, observation] = await Promise.all([
      collect(query),
      observe({
        profile: backend.profile,
        transportOptions: backend.transportOptions,
        deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
      }),
    ]);
    if (report.kind !== "dure.sessions.list") return report;
    return {
      ...report,
      backendRelease: {
        profileId: backend.profile.id,
        ...backendReleaseCurrency(observation, clientVersion),
      },
    };
  };
}

export function sessionQueryExitCode(report) {
  if (report.kind === "dure.sessions.error") return 2;
  // A listing across backends still succeeds when only some of them answered.
  return report.backends?.every((backend) => backend.status === "error") ? 2 : 0;
}

// A provider that needs input or approval is not merely waiting: the Host's
// attention is what the person has to act on, so it takes the column. One
// stopped at its sign-in says so, because signing in is what it waits for. A
// failed turn names why it failed when the Host knows, such as
// error:rate_limit.
function activityColumn(state) {
  if (!state) return "-";
  if (isSignedOut(state)) return "signed_out";
  if (state.attention !== "none") {
    return state.turnFailure ? `${state.attention}:${state.turnFailure}` : state.attention;
  }
  return state.backgroundWork ? "waiting+background" : state.activity;
}

// Messages unsent input holds back, and for how long, measured against the
// same observation as IDLE. An agent with held messages is not idle.
function heldColumn(session) {
  const held = session.heldPrompts;
  return held
    ? `${held.count} for ${formatDuration(session.liveness.observedAtMs - held.sinceMs)}`
    : "-";
}

// When recovery continues a row's waiting Agents, measured against the same
// observation as IDLE. A row that names Agents its backend could not report
// on is unknown; a wait whose time has come is due.
function continuesColumn(session) {
  const waits = session.recoveryWaits;
  if (waits === null) return session.clientProjection.agents.length > 0 ? "unknown" : "-";
  if (!waits?.length) return "-";
  return waits.map((wait) => {
    const remainingMs = wait.resumeAtMs - session.liveness.observedAtMs;
    return remainingMs > 0 ? `in ${formatDuration(remainingMs)}` : "due";
  }).join(",");
}

export const SESSION_TABLE_HEADER =
  "SESSION\tWORKSPACE\tPROVIDER\tPID\tLIVE\tCPU\tPROCS\tCWD\tACTIVITY\tIDLE\tHELD\tAGENTS\tACCOUNT\tFAILURE\tPROGRESS\tCONTINUES";

export function sessionTableRow(session) {
  return [
    session.sessionId,
    session.workspaceId,
    session.provider.id,
    session.provider.pid,
    session.liveness.state,
    // Percent of one CPU, like top: a Session keeping two cores busy reads 200%.
    session.processLoad ? `${session.processLoad.cpuPercent}%` : "-",
    session.processLoad?.processCount ?? "-",
    session.cwd ?? "-",
    activityColumn(session.runtime?.agentRuntimeState),
    // The age the Host measured, so the column does not grow while it is read.
    session.runtime?.semanticIdleMs ? formatDuration(Number(session.runtime.semanticIdleMs)) : "-",
    heldColumn(session),
    session.clientProjection.agents
      .map((agent) => agent.displayName ?? agent.name ?? agent.id ?? "?")
      .join(",") || "-",
    session.clientProjection.state === "current" ? session.clientProjection.agents.map((agent) => agent.accountReference ?? "unknown").join(",") : "unknown",
    session.failure
      ? `${session.failure.code} (${session.failure.correlationId})`
      : "-",
    session.runtime?.agentRuntimeState?.progress?.progress_unconfirmed ? "progress_unconfirmed" : session.runtime?.agentRuntimeState?.progress?.report.phase ?? "unknown",
    continuesColumn(session),
  ].join("\t");
}

/** How to reach the rows a page left out, or null when none remain. */
export function sessionPageNotice(report) {
  const backend = report.source.profileId ? ` --backend ${report.source.profileId}` : "";
  if (report.pagination?.nextCursor) {
    return `Next page: dure ls --cursor ${report.pagination.nextCursor}${backend}`;
  }
  return report.truncation.items
    ? `Inventory truncated. Use dure ls --cursor start${backend} to enumerate all pages.`
    : null;
}

export function formatSessionQuery(report) {
  if (report.kind === "dure.sessions.error") {
    return [`Dure sessions unavailable: ${report.error.code}`,
      report.error.message,
      Array.isArray(report.error.recovery) ? report.error.recovery.join(" ") : null,
      Array.isArray(report.error.discover) ? report.error.discover.join(" ") : null,
    ].filter(Boolean).join("\n");
  }
  const sessions = report.kind === "dure.sessions.list" ? report.sessions : [report.session];
  // A filtered or truncated page can be empty; keep its truncation notice.
  const lines = sessions.length === 0 ? ["No Dure sessions."] : [
    SESSION_TABLE_HEADER,
    ...sessions.map(sessionTableRow),
  ];
  const notice = sessionPageNotice(report);
  if (notice) lines.push(notice);
  const release = backendReleaseNotice(report.backendRelease?.profileId, report.backendRelease);
  if (release) lines.push(release);
  return lines.join("\n");
}
