// Durable, versioned per-Run scope cards (`agent_scope.v1`).
// Editable only by the owner; readable by the agent itself and by any peer.
import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { isCallerAgent } from "./caller-agent.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { localBackend } from "./run-parent.mjs";

export const AGENT_SCOPE_CAPABILITY = "agent_scope.v1";

const SCOPE_GET_OPERATION = "agent_scope.get";
const SCOPE_HISTORY_OPERATION = "agent_scope.history";
const SCOPE_PUT_OPERATION = "agent_scope.put";

const SCOPE_REFUSALS = Object.freeze({
  agent_scope_owner_only:
    "Only the owner can edit a Run's scope card. Agents may read their own and peer scope cards, but cannot modify them.",
  request_conflict:
    "The scope card changed before this edit was saved. Read the latest revision and try again.",
  idempotency_conflict:
    "That idempotency key was already used with a different scope card.",
  backend_request_invalid:
    "The scope card request is invalid. Check the objective, lists, quotes and revision numbers.",
});

const supportsAgentScope = (backend) =>
  backend?.profile?.expected?.capabilities?.includes(AGENT_SCOPE_CAPABILITY) === true;

const agentScopeUnsupported = (backend) =>
  backendCapabilityUnsupported(backend, AGENT_SCOPE_CAPABILITY, "read or edit a Run's scope card");

function validQuote(quote) {
  return (
    quote !== null &&
    typeof quote === "object" &&
    !Array.isArray(quote) &&
    typeof quote.text === "string" &&
    quote.text.trim().length > 0 &&
    (quote.context === undefined || (typeof quote.context === "string" && quote.context.trim().length > 0)) &&
    Number.isSafeInteger(quote.recordedAtMs) &&
    quote.recordedAtMs >= 0
  );
}

function validScopeCard(card, agentId) {
  return (
    card !== null &&
    typeof card === "object" &&
    !Array.isArray(card) &&
    card.schemaVersion === 1 &&
    isDureDomainIdV1(card.agentId) &&
    (agentId === undefined || card.agentId === agentId) &&
    Number.isSafeInteger(card.revision) &&
    card.revision >= 1 &&
    typeof card.objective === "string" &&
    card.objective.trim().length > 0 &&
    Array.isArray(card.mayDecide) &&
    card.mayDecide.every((item) => typeof item === "string") &&
    Array.isArray(card.mustNotDo) &&
    card.mustNotDo.every((item) => typeof item === "string") &&
    Array.isArray(card.ownerQuotes) &&
    card.ownerQuotes.every(validQuote) &&
    (card.changeNote === undefined || typeof card.changeNote === "string") &&
    Number.isSafeInteger(card.createdAtMs) &&
    card.createdAtMs >= 0 &&
    Number.isSafeInteger(card.updatedAtMs) &&
    card.updatedAtMs >= card.createdAtMs
  );
}

function validScopeHistory(page, agentId) {
  return (
    page !== null &&
    typeof page === "object" &&
    !Array.isArray(page) &&
    page.schemaVersion === 1 &&
    isDureDomainIdV1(page.agentId) &&
    (agentId === undefined || page.agentId === agentId) &&
    Number.isSafeInteger(page.currentRevision) &&
    page.currentRevision >= 0 &&
    Array.isArray(page.revisions) &&
    page.revisions.every((card) => validScopeCard(card, page.agentId)) &&
    typeof page.hasMore === "boolean" &&
    (page.nextBeforeRevision === undefined ||
      (Number.isSafeInteger(page.nextBeforeRevision) && page.nextBeforeRevision >= 1))
  );
}

function mappedScopeRefusal(error) {
  const code = error?.details?.code;
  if (typeof code !== "string" || !Object.hasOwn(SCOPE_REFUSALS, code)) return null;
  return {
    code,
    message: typeof error.details?.message === "string" && error.details.message.trim()
      ? error.details.message
      : SCOPE_REFUSALS[code],
  };
}

/** Reads an Agent's current scope card (or one exact `revision`). When
 * `agentId` is omitted, attaches `caller` from the environment for local self-lookup. */
export async function requestAgentScope({
  backend,
  requestBackend,
  agentId,
  revision,
  environment = process.env,
}) {
  const unsupported = agentScopeUnsupported(backend);
  if (unsupported) return { error: unsupported };
  const caller = agentId === undefined && localBackend(backend) ? callerClaim(environment) : null;
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(),
      operation: SCOPE_GET_OPERATION,
      requiredCapabilities: [AGENT_SCOPE_CAPABILITY],
      body: {
        schemaVersion: 1,
        ...(agentId !== undefined ? { agentId } : {}),
        ...(revision !== undefined ? { revision } : {}),
        ...(caller ? { caller } : {}),
      },
    }, backend.transportOptions);
  } catch (error) {
    const refusal = mappedScopeRefusal(error);
    if (refusal) return { error: refusal };
    throw error;
  }
  const result = response.result;
  if (
    result?.schemaVersion !== 1 ||
    !isDureDomainIdV1(result.agentId) ||
    (agentId !== undefined && result.agentId !== agentId) ||
    (result.scope !== null && !validScopeCard(result.scope, result.agentId))
  ) {
    throw Object.assign(new Error("The backend returned an invalid scope card."), {
      code: "runs_response_invalid",
    });
  }
  return { agentId: result.agentId, scope: result.scope };
}

/** Best-effort scope read for `dure runs show`: returns `{}` on older backends
 * or when no scope card has been set, and never fails `show`. */
export async function readRunScope({ backend, requestBackend, agentId }) {
  if (!supportsAgentScope(backend)) return {};
  try {
    const { scope } = await requestAgentScope({ backend, requestBackend, agentId });
    return scope ? { scope } : {};
  } catch {
    return {};
  }
}

/** Reads newest-first scope revision history for an Agent (or self when omitted). */
export async function requestAgentScopeHistory({
  backend,
  requestBackend,
  agentId,
  beforeRevision,
  limit,
  environment = process.env,
}) {
  const unsupported = agentScopeUnsupported(backend);
  if (unsupported) return { error: unsupported };
  const caller = agentId === undefined && localBackend(backend) ? callerClaim(environment) : null;
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(),
      operation: SCOPE_HISTORY_OPERATION,
      requiredCapabilities: [AGENT_SCOPE_CAPABILITY],
      body: {
        schemaVersion: 1,
        ...(agentId !== undefined ? { agentId } : {}),
        ...(beforeRevision !== undefined ? { beforeRevision } : {}),
        ...(limit !== undefined ? { limit } : {}),
        ...(caller ? { caller } : {}),
      },
    }, backend.transportOptions);
  } catch (error) {
    const refusal = mappedScopeRefusal(error);
    if (refusal) return { error: refusal };
    throw error;
  }
  const result = response.result;
  if (!validScopeHistory(result, agentId)) {
    throw Object.assign(new Error("The backend returned an invalid scope history."), {
      code: "runs_response_invalid",
    });
  }
  return { agentId: result.agentId, history: result };
}

/** Writes a new scope card revision as the owner. Agent shells carry `caller`
 * (locally) or `by: "agent"` (over SSH) so the backend refuses them. */
export async function requestAgentScopePut({
  backend,
  requestBackend,
  agentId,
  expectedRevision,
  idempotencyKey = `scope-${randomUUID()}`,
  objective,
  mayDecide = [],
  mustNotDo = [],
  ownerQuotes = [],
  changeNote,
  environment = process.env,
  loadRegistry,
  callerBackend,
}) {
  const unsupported = agentScopeUnsupported(backend);
  if (unsupported) return { error: unsupported };
  const local = localBackend(backend);
  const claim = callerClaim(environment);
  const partialAgentEnv = Boolean(
    environment?.HMUX_SESSION_ID || environment?.HMUX_WORKSPACE_ID || environment?.DURE_AGENT_ID,
  ) && !claim;
  const caller = local ? claim : undefined;
  const byAgent = partialAgentEnv || (!local && (claim?.agentId !== undefined ||
    await isCallerAgent({ environment, loadRegistry, callerBackend, requestBackend })));
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(),
      operation: SCOPE_PUT_OPERATION,
      requiredCapabilities: [AGENT_SCOPE_CAPABILITY],
      body: {
        schemaVersion: 1,
        agentId,
        expectedRevision,
        idempotencyKey,
        objective,
        mayDecide,
        mustNotDo,
        ownerQuotes,
        ...(changeNote !== undefined ? { changeNote } : {}),
        ...(caller ? { caller } : {}),
        ...(byAgent ? { by: "agent" } : {}),
      },
    }, backend.transportOptions);
  } catch (error) {
    const refusal = mappedScopeRefusal(error);
    if (refusal) return { error: refusal };
    throw error;
  }
  const result = response.result;
  if (
    result?.schemaVersion !== 1 ||
    !validScopeCard(result.scope, agentId) ||
    result.scope.revision < 1
  ) {
    throw Object.assign(new Error("The backend returned an invalid scope card."), {
      code: "runs_response_invalid",
    });
  }
  return { scope: result.scope };
}

function scopeCommandLine({ selector, backendId }, subaction, ...options) {
  return dureCommandLine([
    "runs",
    "scope",
    ...(subaction ? [subaction] : []),
    ...(selector ? [selector] : []),
    ...options,
    ...(backendId ? ["--backend", backendId] : []),
  ]);
}

const SCOPE_NO_APPROVAL_NOTE =
  "Note: a scope card is no approval for money, limits, credentials, or wider permissions.";

function formatIsoTime(ms) {
  if (!Number.isFinite(ms) || Math.abs(ms) > 8_640_000_000_000_000) return String(ms);
  return new Date(ms).toISOString().replace(/\.\d{3}Z$/u, "Z");
}

function formatQuoteLine(quote) {
  const meta = [quote.context, formatIsoTime(quote.recordedAtMs)].filter(Boolean).join(", ");
  return `  - "${quote.text}" (${meta})`;
}

export function formatScopeCard(scope, reference, { requestedRevision } = {}) {
  const label = reference.name ?? reference.agentId ?? "Agent";
  if (!scope) {
    if (requestedRevision !== undefined) {
      return [`${label}: no scope card revision ${requestedRevision} found.`];
    }
    return [
      `${label}: no scope card recorded.`,
      ...(reference.selector
        ? [`Set one: ${scopeCommandLine(reference, "set")} --objective "..."`]
        : []),
    ];
  }
  const lines = [
    `${label}: scope card (revision ${scope.revision}, updated ${formatIsoTime(scope.updatedAtMs)})`,
    `Objective: ${scope.objective}`,
  ];
  if (scope.mayDecide.length > 0) {
    lines.push("May decide:", ...scope.mayDecide.map((item) => `  - ${item}`));
  }
  if (scope.mustNotDo.length > 0) {
    lines.push("Must not do:", ...scope.mustNotDo.map((item) => `  - ${item}`));
  }
  if (scope.ownerQuotes.length > 0) {
    lines.push("Owner's words, as recorded on this card:", ...scope.ownerQuotes.map(formatQuoteLine));
  }
  if (scope.changeNote) {
    lines.push(`Change note: ${scope.changeNote}`);
  }
  lines.push(SCOPE_NO_APPROVAL_NOTE);
  if (reference.selector) {
    lines.push(`History: ${scopeCommandLine(reference, "history")}`);
  }
  return lines;
}

export function formatScopeHistory(history, reference) {
  const label = reference.name ?? reference.agentId ?? "Agent";
  if (history.revisions.length === 0) {
    return [
      history.currentRevision === 0
        ? `${label}: no scope card revisions recorded.`
        : `${label}: no earlier scope card revisions before that cursor (current revision ${history.currentRevision}).`,
    ];
  }
  const lines = [
    `${label}: scope card history (current revision ${history.currentRevision}, showing ${history.revisions.length})`,
  ];
  for (const rev of history.revisions) {
    const header = `rev ${rev.revision} (${formatIsoTime(rev.updatedAtMs)})${rev.changeNote ? ` — ${rev.changeNote}` : ""}`;
    lines.push(header, `  Objective: ${rev.objective}`);
    if (rev.mayDecide.length > 0) {
      lines.push(`  May decide (${rev.mayDecide.length}): ${rev.mayDecide.join("; ")}`);
    }
    if (rev.mustNotDo.length > 0) {
      lines.push(`  Must not do (${rev.mustNotDo.length}): ${rev.mustNotDo.join("; ")}`);
    }
    if (rev.ownerQuotes.length > 0) {
      lines.push(
        `  Owner's words, as recorded on this card (${rev.ownerQuotes.length}): ${rev.ownerQuotes.map((q) => `"${q.text}"`).join("; ")}`,
      );
    }
  }
  lines.push(SCOPE_NO_APPROVAL_NOTE);
  if (history.hasMore && history.nextBeforeRevision !== undefined && reference.selector) {
    lines.push(
      `More history: ${scopeCommandLine(reference, "history", "--before-revision", String(history.nextBeforeRevision))}`,
    );
  }
  return lines;
}

export function formatRunScopeSummary(scope, reference) {
  if (!scope) return [];
  const oneLine = scope.objective.replace(/\s+/gu, " ").trim();
  const clipped = oneLine.length > 140 ? `${oneLine.slice(0, 139)}…` : oneLine;
  const counts = [
    scope.mayDecide.length ? `${scope.mayDecide.length} may decide` : null,
    scope.mustNotDo.length ? `${scope.mustNotDo.length} must not do` : null,
    scope.ownerQuotes.length ? `${scope.ownerQuotes.length} owner ${scope.ownerQuotes.length === 1 ? "quote" : "quotes"}` : null,
  ].filter(Boolean);
  return [
    `Scope (rev ${scope.revision}): ${clipped}`,
    ...(counts.length ? [`Scope rules: ${counts.join(", ")}`] : []),
    `Scope card: ${scopeCommandLine(reference, "show")}`,
  ];
}
