export { loadSessionClientProjection } from "./client-registry.mjs";
import { backendReleaseNotice } from "./backend-release.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { runBoundedCommand } from "./bounded-command.mjs";
import {
  applySelectedProbeReceipts,
  attachCapabilitiesManifest,
  readHmuxCapabilitiesManifest,
  selectProbeTargets,
} from "./hmux-capabilities-cache.mjs";
import { exactKeys, record } from "./contracts/wire-validation.mjs";
import {
  MAX_SESSIONS_LIST_ITEMS,
  parseSessionsListResult,
} from "./contracts/sessions-list.mjs";
import { findAgentPane, parseClientPresentation } from "./client-presentation-state.mjs";
import { folderQuestionNotices, loginWaitNotices } from "./run-startup-gate.mjs";
import { supportsHmuxCapability } from "./runtime-diagnostics.mjs";
import { sessionFailureDetail } from "./session-failure-detail.mjs";
import { hostBuildNotices } from "./session-host-build.mjs";
import { bindingProjection } from "./session-naming.mjs";
import { SESSION_TABLE_HEADER, sessionTableIds, sessionTableRow } from "./session-table.mjs";
import {
  HMUX_SESSION_PAGINATION_CAPABILITY, SESSION_PAGINATION_CAPABILITY,
  compareSessionIdentities, parseSessionCursor, sessionCursor,
} from "./session-cursor.mjs";
import {
  PROBE_STATUSES_WITH_GENERATION,
  probeBatches,
  probeProjectionsFor,
  probeSessionBatch,
} from "./session-probe.mjs";
import {
  GENERATION_FIELDS,
  SESSION_QUERY_SCHEMA_VERSION,
  accountReference,
  boundedString,
  projectSession,
  projectSessionObservation,
  projectedGeneration,
  sameGeneration,
} from "./session-runtime-projection.mjs";

export { SESSION_QUERY_SCHEMA_VERSION } from "./session-runtime-projection.mjs";
export const DEFAULT_SESSION_QUERY_DEADLINE_MS = 2_500;
const MAX_SESSION_QUERY_DEADLINE_MS = 10_000;
const DEFAULT_SESSION_PROBE_BUDGET_MS = 1_000;
const MAX_SESSION_QUERY_ITEMS = MAX_SESSIONS_LIST_ITEMS;
export const MAX_SESSION_QUERY_OUTPUT_BYTES = 1024 * 1024;
const MAX_HMUX_SESSION_CATALOG_BYTES = 960 * 1024;
export const BOUNDED_BACKEND_SESSION_CATALOG_CAPABILITY =
  "sessions.list.bounded_catalog_v1";
const BOUNDED_HMUX_SESSION_CATALOG_CAPABILITY =
  "bounded_session_catalog_query_v1";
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

function currentClientBindingTargets(registry, bindingSource, bindingHostId, boundSpaces) {
  const targets = new Map();
  const add = (binding) => {
    const identity = bindingIdentity(binding, bindingSource, bindingHostId);
    if (!identity || targets.has(identity)) return;
    targets.set(identity, {
      sessionId: binding.sessionId,
      workspaceId: binding.workspaceId,
    });
  };
  if (!boundSpaces) {
    for (const agent of registry.agents ?? []) add(agent?.runtimeBinding);
  }
  const spaces = boundSpaces ?? registry.clientPresentation?.spaces;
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

export function sessionIdentity(session) {
  const workspaceId = session.workspaceId ?? session.workspace_id;
  const sessionId = session.sessionId ?? session.session_id;
  return boundedString(workspaceId) && boundedString(sessionId)
    ? `${workspaceId}\u0000${sessionId}`
    : null;
}

export const isUnprobed = (session) => session?.liveness?.health === "unprobed";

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

// Null means that the binding did not record a generation to compare.
function exactBindingGeneration(binding, generation) {
  let matched = null;
  for (const candidate of [
    binding?.conversationIdentity,
    binding?.stopFence,
    binding,
  ]) {
    const projected = projectedGeneration(candidate);
    if (!projected) continue;
    if (sameGeneration(generation, projected)) return true;
    matched = false;
  }
  return matched;
}

// Only the pane's own registered Agent can supply a generation or provider
// for this backend and Session. Other panes may share the same probe receipt.
export function paneAgentBinding(pane, registry, session) {
  if (!pane.agentId) return {};
  const { sessionId, workspaceId, source, hostId } = pane.binding;
  const agent = registry.agents?.find((candidate) => candidate.id === pane.agentId &&
    matchingBinding(candidate.runtimeBinding, sessionId, workspaceId, source, hostId));
  if (!agent) return {};
  const exact = exactBindingGeneration(agent.runtimeBinding, session.runtime.generation);
  return {
    replaced: session.liveness.exactGeneration && exact === false,
    providerId: exact && boundedString(agent.provider, 128) ? agent.provider : null,
  };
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
    accountReference: accountReference(agent.executionProfile, agent.credentialId, agent.accountId,
      agent.runtimeBinding?.credentialId),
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
  const { state, agents } = bindingProjection(candidates, {
    exactRuntimeGeneration,
    exact: (agent) => exactBindingGeneration(agent.runtimeBinding, generation),
    project: (agent) => clientAgentProjection(agent, presentation),
  });
  return { state, ...source, agents };
}

/** Validate once before backend selection and fan-out, and at the same
 * boundary for callers that submit a single query directly. */
export function sessionQueryTimingError(action, deadlineMs, probeBudgetMs) {
  for (const [value, flag, minimum] of [[deadlineMs, "--deadline-ms", 1], [probeBudgetMs, "--probe-budget-ms", 0]]) {
    if (value === undefined || (Number.isSafeInteger(value) && value >= minimum && value <= MAX_SESSION_QUERY_DEADLINE_MS)) continue;
    return errorReport(action, "dure_session_query_invalid", Date.now(), 0, {
      deadlineMs: DEFAULT_SESSION_QUERY_DEADLINE_MS,
      probeBudgetMs: DEFAULT_SESSION_PROBE_BUDGET_MS,
      maxItems: MAX_SESSION_QUERY_ITEMS,
      maxOutputBytes: MAX_SESSION_QUERY_OUTPUT_BYTES,
    }, { message: `${flag} must be an integer from ${minimum} to ${MAX_SESSION_QUERY_DEADLINE_MS}.` });
  }
}

function commandErrorCode(result) {
  if (result.kind === "timeout" || result.kind === "aborted") {
    return "hmux_session_query_timeout";
  }
  if (result.kind === "output_limit") return "hmux_session_query_output_limit";
  if (result.kind === "unavailable") return "hmux_session_query_unavailable";
  return "hmux_session_query_failed";
}

export function errorReport(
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

function probeGenerationMatches(session, receipt) {
  return GENERATION_FIELDS.every(
    ([projected, source]) => session[source] === receipt[projected],
  );
}

function applyProbeReceipt(session, receipt) {
  const status =
    session && PROBE_STATUSES_WITH_GENERATION.has(receipt.status) &&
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
    ...(session ?? { session_id: receipt.sessionId, workspace_id: receipt.workspaceId }),
    effectiveLifecycle,
    health,
    // Runtime facts and their output fence must come from the same exact Host
    // observation, never from the earlier no-probe catalog snapshot.
    agentRuntimeState: health === "healthy" ? receipt.agentRuntimeState ?? null : null,
    semanticIdleMs: health === "healthy" ? receipt.semanticIdleMs ?? null : null,
    processLoad: health === "healthy" ? receipt.processLoad ?? null : null,
    providerConversationIdentity: health === "healthy" ? receipt.providerConversationIdentity ?? null : null,
    ...(health === "healthy" && receipt.workingDirectory !== undefined
      ? { workingDirectory: receipt.workingDirectory }
      : {}),
    ...(health === "healthy" && receipt.outputSequence !== undefined
      ? { output_seq: receipt.outputSequence }
      : {}),
  };
}

function boundSessionReport({ startedAt, limits, targets, source }, sessions = [], outcomes = new Map()) {
  const omittedCount = targets.length - sessions.length - outcomes.size;
  return {
    sessions, outcomes, complete: omittedCount === 0, partial: omittedCount > 0,
    source, durationMs: Math.max(0, Date.now() - startedAt), limits,
    truncation: { items: omittedCount > 0, omittedCount },
  };
}

// A probe answers one exact identity per slot. Only a validated not_found
// proves absence, even when a different slot or batch did not answer.
async function probeBoundSessions(options) {
  const { hmuxCommand, startedAt, limits, registry, execute, signal, targets, projections } = options;
  const sessions = [];
  const outcomes = new Map();
  const presentation = parseClientPresentation(registry.clientPresentation);
  const probeStartedAt = Date.now();
  let maxCaptureBytes = limits.maxOutputBytes;
  for (const batch of probeBatches(targets, limits.maxItems)) {
    const now = Date.now();
    const remainingMs = limits.deadlineMs - Math.max(0, now - startedAt);
    const budgetMs = Math.min(limits.probeBudgetMs - Math.max(0, now - probeStartedAt),
      remainingMs - LOCAL_HMUX_PROBE_PROCESS_GRACE_MS);
    if (budgetMs <= 0 || maxCaptureBytes <= 0 || signal?.aborted) break;
    const result = await probeSessionBatch({
      hmuxCommand, execute, signal, targets: batch, projections, budgetMs,
      // Hmux starts its probe clock after process startup.
      timeoutMs: remainingMs, maxCaptureBytes,
    });
    // A late or oversized answer leaves its panes unavailable. A failed Hmux is an error.
    if (result.failure && !["timeout", "aborted", "output_limit"].includes(result.failure.kind)) {
      const failedAtMs = Date.now();
      return errorReport("list", commandErrorCode(result.failure), failedAtMs, Math.max(0, failedAtMs - startedAt), limits);
    }
    if (!result.receipts || result.bytes > maxCaptureBytes) break;
    maxCaptureBytes -= result.bytes;
    const observedAtMs = Date.now();
    for (const receipt of result.receipts) {
      const { sessionId, workspaceId, status, errorCode } = receipt;
      if (status === "not_found") {
        outcomes.set(sessionIdentity(receipt), "absent");
      } else if (status === "lookup_failed" &&
        ["hmux_session_ambiguous", "hmux_discovery_generation_ambiguous"].includes(errorCode)) {
        outcomes.set(sessionIdentity(receipt), "ambiguous");
      } else if (PROBE_STATUSES_WITH_GENERATION.has(status)) {
        const generation = projectedGeneration(receipt);
        const { liveness, directory, idleSinceMs, conversation } = projectSessionObservation(
          applyProbeReceipt(null, receipt), generation, observedAtMs,
        );
        sessions.push({
          sessionId, workspaceId, runtime: { generation }, liveness, cwd: directory?.path ?? null, idleSinceMs,
          // A probe carries no catalog process descriptor.
          provider: { id: conversation?.providerId ?? null, pid: null, process: { pid: null, startMarker: null } },
          clientProjection: clientProjection(registry, presentation, sessionId, workspaceId,
            generation, liveness.exactGeneration, observedAtMs, "local", "local"),
        });
      }
    }
  }
  return boundSessionReport(options, sessions, outcomes);
}

function parseBackendPayload(result, action) {
  if (action === "list") return parseSessionsListResult(result);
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
  // The Sessions a first page lists first: by default those the app binds.
  prioritized: prioritizedTargets,
  // For Spaces, observe just these saved bindings on the selected backend.
  boundSpaces,
  deadlineMs = DEFAULT_SESSION_QUERY_DEADLINE_MS,
  probeBudgetMs = DEFAULT_SESSION_PROBE_BUDGET_MS,
  backend = null,
  execute = runBoundedCommand,
  requestBackend = performBackendProfileRequest,
  hmuxCapabilitiesCache,
  skipProbeIdentities,
  signal,
} = {}) {
  const invalid = sessionQueryTimingError(action, deadlineMs, probeBudgetMs);
  if (invalid) return invalid;
  const deadline = deadlineMs;
  const probeBudget = Math.min(deadline, probeBudgetMs);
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
  const profile = backend?.profile;
  if (backend && (backend.error || !profile)) {
    return backendErrorReport(action, backend.error, profile, startedAt, limits);
  }
  const bindingSource = profile?.transport.kind === "ssh" ? "ssh" : "local";
  const bindingHostId = bindingSource === "ssh" ? profile.id : "local";
  const source = profile
    ? { kind: "backend_profile", appDaemonRequired: false, profileId: profile.id,
        transport: profile.transport.kind, backend: null }
    : { kind: "local_hmux", appDaemonRequired: false };
  const targets = boundSpaces
    ? currentClientBindingTargets(registry, bindingSource, bindingHostId, boundSpaces)
    : prioritizedTargets;
  const probeOptions = { hmuxCommand, startedAt, limits, source, registry, execute, signal, targets };
  if (boundSpaces && targets.length === 0) return boundSessionReport(probeOptions);

  let parsed;
  let probeProjections = [];
  let capabilitiesManifest;
  if (backend) {
    let response;
    try {
      const boundedCatalog =
        profile.expected?.capabilities?.includes(
          BOUNDED_BACKEND_SESSION_CATALOG_CAPABILITY,
        ) === true;
      const prioritized = boundedCatalog && !page
        ? (targets ?? currentClientBindingTargets(registry, bindingSource, bindingHostId))
          .slice(0, MAX_SESSION_QUERY_ITEMS)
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
    source.backend = response.backend;
  } else {
    const prioritized = action === "list" && !page
      ? (targets ?? currentClientBindingTargets(registry, bindingSource, bindingHostId)).slice(0, MAX_SESSION_QUERY_ITEMS)
      : [];
    if (action === "list") {
      const capabilityRead = await readHmuxCapabilitiesManifest({
        hmuxCommand, deadline, startedAt, signal, execute, hmuxCapabilitiesCache,
      });
      if (!capabilityRead.ok) {
        return errorReport(
          action,
          commandErrorCode(capabilityRead.capability),
          capabilityRead.observedAtMs,
          capabilityRead.durationMs,
          limits,
        );
      }
      const { manifest, observedAtMs: capabilityObservedAtMs, durationMs: capabilityDurationMs } = capabilityRead;
      probeProjections = probeProjectionsFor(manifest);
      if (boundSpaces && supportsHmuxCapability(manifest, "exact_session_probe_batch_v1")) {
        return probeBoundSessions({ ...probeOptions, projections: probeProjections });
      }
      capabilitiesManifest = manifest;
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
    if (action === "list" && !boundSpaces && !parsed.error) {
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
        const { indices: toProbeIndices, targets } = selectProbeTargets(
          selected, skipProbeIdentities, sessionIdentity,
        );
        const remainingMs = Math.max(0, deadline - durationMs);
        const probeWindowMs = Math.min(
          probeBudget,
          Math.max(0, remainingMs - LOCAL_HMUX_PROBE_PROCESS_GRACE_MS),
        );
        parsed.sessions = prioritized;
        if (targets.length > 0 && probeWindowMs > 0) {
          const result = await probeSessionBatch({
            hmuxCommand, execute, signal, targets, projections: probeProjections,
            budgetMs: probeWindowMs, timeoutMs: remainingMs, maxCaptureBytes: MAX_SESSION_QUERY_OUTPUT_BYTES,
          });
          if (result.receipts) {
            parsed.sessions = applySelectedProbeReceipts(selected, toProbeIndices, result.receipts, applyProbeReceipt);
          }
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
  const observationIncomplete = sessions.some(isUnprobed);
  const base = {
    schemaVersion: SESSION_QUERY_SCHEMA_VERSION,
    apiVersion: "dure.sessions/v1",
    kind: `dure.sessions.${action}`,
    complete: true,
    inventoryComplete: omittedCount === 0,
    observationComplete: !observationIncomplete,
    // Only a page that holds the whole census leaves no live Session out.
    aliveComplete: omittedCount === 0 && !page?.after,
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
  return attachCapabilitiesManifest(report, capabilitiesManifest);
}

export function sessionQueryExitCode(report) {
  if (report.kind === "dure.sessions.error") return 2;
  // A listing across backends still succeeds when only some of them answered.
  return report.backends?.every((backend) => backend.status === "error") ? 2 : 0;
}

/** How to reach the rows a page left out, or null when none remain. A listing
 * that left rows out also says whether a live Session can be among them. */
export function sessionPageNotice(report) {
  const backend = report.source.profileId ? ` --backend ${report.source.profileId}` : "";
  if (report.pagination?.nextCursor) {
    return `Next page: dure ls --cursor ${report.pagination.nextCursor}${backend}`;
  }
  if (!report.truncation.items) return null;
  const pages = `Use dure ls --cursor start${backend} to enumerate all pages.`;
  if (!report.aliveComplete) return `Inventory truncated; live sessions may be missing. ${pages}`;
  const omitted = report.truncation.omittedCount;
  const rows = omitted === 1 ? "1 session that is" : `${omitted} sessions that are`;
  return `Every live session is listed. Not shown: ${rows} not alive. ${pages}`;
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
  const show = sessionTableIds(sessions);
  const lines = sessions.length === 0 ? ["No Dure sessions."] : [
    SESSION_TABLE_HEADER,
    ...sessions.map((session) => sessionTableRow(session, show)),
    ...(report.kind === "dure.sessions.show" ? sessionFailureDetail(report.session) : []),
  ];
  lines.push(...folderQuestionNotices(sessions), ...loginWaitNotices(sessions), ...hostBuildNotices(sessions));
  const notice = sessionPageNotice(report);
  if (notice) lines.push(notice);
  const release = backendReleaseNotice(report.backendRelease?.profileId, report.backendRelease);
  if (release) lines.push(release);
  return lines.join("\n");
}
