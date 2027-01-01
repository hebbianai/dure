import { dureCommandLine } from "../dure-command-line.mjs";
import { preparationCheck } from "./agent-login-failures.mjs";
import { heldWake } from "./conversation-writer-reasons.mjs";
import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { record } from "./wire-validation.mjs";

/** Transport-neutral runtime envelopes, shared by the desktop adapter and CLI.
 * Consumers decode the authority fields their projection needs. This contract
 * carries no admission, replacement, or replay policy. */
/** Retained policy observations are read-only, never cleanup or wake authority. */
export function parseAgentRuntimeIdleInspection(value) {
  const nullableTime = (time) => time === null || (Number.isSafeInteger(time) && time >= 0);
  const nullableReason = (reason) => reason === null || typeof reason === "string";
  return record(value) && value.schemaVersion === 1 &&
    (value.policyRevision === undefined || nullableTime(value.policyRevision)) &&
    ["enabled", "disabled", "invalid"].includes(value.configuration) &&
    (value.configuration === "enabled"
      ? Number.isSafeInteger(value.afterMs) && value.afterMs >= 1_000 && value.afterMs <= 2_592_000_000
      : value.afterMs === null) &&
    nullableTime(value.observedAtMs) && value.observedAtMs <= 8_640_000_000_000_000 &&
    typeof value.partial === "boolean" &&
    nullableReason(value.reasonCode) && Array.isArray(value.agents) && value.agents.length <= 64 &&
    value.agents.every((agent) => record(agent) && isDureDomainIdV1(agent.agentId) &&
      typeof agent.state === "string" && nullableTime(agent.observedIdleMs) && nullableReason(agent.reasonCode))
    ? { ...value, ...(value.reclamation === undefined ? {} : {
        reclamation: parseRuntimeReclamation(value.reclamation) ?? {
          schemaVersion: 1, state: "unavailable", observedAtMs: null,
          scope: "latest_runtime_transition_admissions", scanned: 0, limit: 64,
          partial: true, reasonCode: "runtime_reclamation_response_invalid", entries: [],
        },
      }) } : undefined;
}

/** A read-only outcome projection, never a wake/stop fence. Unknown optional
 * evidence cannot invalidate policy observations or authorize success. */
export function parseRuntimeReclamation(value) {
  const time = (v) => Number.isSafeInteger(v) && v >= 0 && v <= 8_640_000_000_000_000;
  const code = (v) => typeof v === "string" && /^[a-z][a-z0-9_]{0,159}$/.test(v);
  if (!record(value) || value.schemaVersion !== 1 ||
      !["available", "unavailable"].includes(value.state) ||
      value.scope !== "latest_runtime_transition_admissions" || value.limit !== 64 ||
      !(value.observedAtMs === null || time(value.observedAtMs)) ||
      !Number.isSafeInteger(value.scanned) || value.scanned < 0 || value.scanned > 64 ||
      typeof value.partial !== "boolean" || !(value.reasonCode === null || code(value.reasonCode)) ||
      !Array.isArray(value.entries) || value.entries.length > value.scanned ||
      (value.state === "unavailable" && (value.entries.length !== 0 || value.reasonCode === null)) ||
      (value.state === "available" && (value.observedAtMs === null || value.reasonCode !== null))) return undefined;
  const entries = value.entries.map((entry) => {
    if (!record(entry) || !isDureDomainIdV1(entry.agentId) || !isDureDomainIdV1(entry.providerId) ||
        !isDureDomainIdV1(entry.operationId) || !Number.isSafeInteger(entry.journalRevision) || entry.journalRevision < 1 ||
        !code(entry.stage) || !code(entry.stopState) || !code(entry.wakeState) ||
        !(entry.sourceSessionId === null || isDureDomainIdV1(entry.sourceSessionId)) ||
        !time(entry.requestedAtMs) || !time(entry.updatedAtMs) || entry.updatedAtMs < entry.requestedAtMs ||
        !(entry.reasonCode === null || code(entry.reasonCode))) return undefined;
    return entry;
  });
  return entries.every(Boolean) && new Set(entries.map((e) => e.operationId)).size === entries.length
    ? { ...value, entries } : undefined;
}

export function agentRuntimeIdleConfigureBody({ command, afterMs, expectedRevision }) {
  if (!Number.isSafeInteger(expectedRevision) || expectedRevision < 0 ||
      expectedRevision >= Number.MAX_SAFE_INTEGER) return undefined;
  if (command === "disable" && afterMs === undefined) {
    return { schemaVersion: 1, expectedRevision, policy: { mode: "disabled" } };
  }
  const milliseconds = Number(afterMs);
  if (command !== "set" || String(milliseconds) !== afterMs ||
      !Number.isSafeInteger(milliseconds) || milliseconds < 1_000 || milliseconds > 2_592_000_000) {
    return undefined;
  }
  return { schemaVersion: 1, expectedRevision, policy: { mode: "enabled", afterMs: milliseconds } };
}

export function hasRequiredRuntimeFields(value, keys, ...presentOptional) {
  // Additive response fields do not change the identity or values we consume.
  return [...keys, ...presentOptional].every((key) => Object.hasOwn(value, key));
}

function receiptEnvelope(value, agentId) {
  return (
    record(value) &&
    value.schemaVersion === 1 &&
    value.agentId === agentId &&
    Number.isSafeInteger(value.selectionRevision) &&
    value.selectionRevision > 0 &&
    (value.transitionLineage === undefined ||
      (record(value.transitionLineage) &&
        isDureDomainIdV1(value.transitionLineage.operationId) &&
        (value.transitionLineage.predecessorOperationId === undefined ||
          (isDureDomainIdV1(value.transitionLineage.predecessorOperationId) &&
            value.transitionLineage.predecessorOperationId !== value.transitionLineage.operationId))))
  );
}

export function parseAgentRuntimeTransitionEnvelope(value, agentId) {
  return record(value) &&
    value.schemaVersion === 1 &&
    hasRequiredRuntimeFields(value, ["schemaVersion", "receipt"]) &&
    receiptEnvelope(value.receipt, agentId)
    ? value
    : undefined;
}

/** The change an Agent keeps for its rest (#3902), as its backend shows it:
 * in a projection's `atRest`, and in the answer to a request that asked to
 * wait. `choice` holds only what the person changed, and a null `id` is the
 * provider's own default. `cause` says why it ended without applying; one
 * without a cause waits. Anything else reads as no change, so no client
 * shows one it can't read. */
export function parseAgentRuntimeAtRest(value) {
  const time = (at) => Number.isSafeInteger(at) && at >= 0;
  const text = (word) => typeof word === "string" && word.length > 0 && word.length <= 160;
  const choice = record(value) ? value.choice : undefined;
  if (!record(choice) || !text(value.changeId) ||
      !Number.isSafeInteger(value.askedRevision) || value.askedRevision < 1 ||
      !time(value.askedAtMs) || !time(value.deadlineMs) ||
      !(value.cause === undefined || text(value.cause)) ||
      !(choice.interactionProfile === undefined ||
        ["native_cli", "structured_protocol"].includes(choice.interactionProfile))) {
    return undefined;
  }
  const picked = {};
  for (const part of ["account", "model", "effort"]) {
    const pick = choice[part];
    if (pick === undefined) continue;
    if (!record(pick) || !(pick.id === null || text(pick.id))) return undefined;
    picked[part] = { id: pick.id };
  }
  if (choice.interactionProfile !== undefined) picked.interactionProfile = choice.interactionProfile;
  // A move to another provider, on one of its logins (#2857), stands alone.
  if (choice.moveTo !== undefined) {
    const { providerId, account } = record(choice.moveTo) ? choice.moveTo : {};
    if (Object.keys(picked).length > 0 || !text(providerId) || !record(account) ||
        !(account.id === null || text(account.id))) return undefined;
    picked.moveTo = { providerId, account: { id: account.id } };
  }
  if (Object.keys(picked).length === 0) return undefined;
  return {
    changeId: value.changeId,
    askedRevision: value.askedRevision,
    choice: picked,
    askedAtMs: value.askedAtMs,
    deadlineMs: value.deadlineMs,
    // Left out when it can't be read: the agent is then told by hand.
    ...(typeof value.goesOnFrom === "string" && value.goesOnFrom ? { goesOnFrom: value.goesOnFrom } : {}),
    ...(value.cause === undefined ? {} : { cause: value.cause }),
  };
}

/** The answer to a request that carried `atRest` and whose change waits. It
 * has no receipt: nothing changed yet. `reasonCode` is the busy reason the
 * same request would have been refused for. */
export function parseAgentRuntimeWaitingEnvelope(value) {
  if (!record(value) || value.schemaVersion !== 1 || Object.hasOwn(value, "receipt") ||
      typeof value.reasonCode !== "string") return undefined;
  const atRest = parseAgentRuntimeAtRest(value.atRest);
  return atRest ? { atRest, reasonCode: value.reasonCode } : undefined;
}

// A newer restart state cannot invalidate the session or block its actions.
export function parsePendingNativeRehost(value) {
  if (value === undefined) return undefined;
  return value?.state === "applying" && isDureDomainIdV1(value.operationId)
    ? {
        state: "applying",
        operationId: value.operationId,
        ...(Number.isSafeInteger(value.startedAtMs) && value.startedAtMs > 0 && { startedAtMs: value.startedAtMs }),
      }
    : { state: "unavailable" };
}

export function parseAgentRuntimeInspectionEnvelope(value, agentId) {
  if (!record(value) || value.schemaVersion !== 1) return undefined;
  const context = value.projectionContext;
  if (value.state !== "unmanaged" &&
      !(value.state === "closed" && !Object.hasOwn(value, "source"))) {
    if (!validProjectionContext(context, agentId)) return undefined;
  }
  if (value.state === "stable") {
    const pending = parsePendingNativeRehost(value.pendingNativeRehost);
    if (pending?.state === "applying" && !agentRuntimeTerminalSession(value)) return undefined;
    return hasRequiredRuntimeFields(value, [
      "state", "schemaVersion", "receipt", "projectionContext",
    ]) && receiptEnvelope(value.receipt, agentId) &&
      context.agent.providerId === value.receipt.providerId
      ? (pending ? { ...value, pendingNativeRehost: pending } : value)
      : undefined;
  }
  if (value.agentId !== agentId) return undefined;
  const identity = ["state", "schemaVersion", "agentId"];
  switch (value.state) {
    case "unmanaged":
      return hasRequiredRuntimeFields(value, identity) ? value : undefined;
    case "closed": {
      const fields = [...identity, "operationId", "stage"];
      const hasSource = Object.hasOwn(value, "source");
      return hasSource === Object.hasOwn(value, "projectionContext") &&
        hasRequiredRuntimeFields(value, fields)
        ? value
        : undefined;
    }
    case "transitioning":
      return hasRequiredRuntimeFields(value, [
        ...identity, "projectionContext", "operationId", "stage", "journalRevision",
        "targetInteractionProfile", "targetExecutionProfile",
      ], ...(value.targetFailure === undefined ? [] : ["targetFailure"]))
        ? value
        : undefined;
    default:
      return undefined;
  }
}

/** Unknown additive observations remain readable. Only a complete, known
 * deferred stop boundary can supply an actionable wake fence. */
export function agentRuntimeWakeTarget(value) {
  return record(value) && value.schemaVersion === 1 && value.state === "transitioning" &&
    value.stage === "source_stopped" && record(value.deferredTarget) &&
    value.deferredTarget.state === "waiting" && isDureDomainIdV1(value.operationId) &&
    Number.isSafeInteger(value.journalRevision) && value.journalRevision > 0
    ? { operationId: value.operationId, expectedJournalRevision: value.journalRevision }
    : undefined;
}

/** An already requested Chat wake can wait for another session. This is
 * read-only evidence, never permission to start or stop a session. */
export function agentRuntimeHeldWake(value, backendId, selectsHolder) {
  return value?.schemaVersion === 1 && value.state === "transitioning" && value.stage === "source_stopped" &&
    value.targetInteractionProfile === "structured_protocol" && value.deferredTarget?.state === "requested"
    ? heldWake(value, backendId, selectsHolder) : undefined;
}

/** Since when a runtime that agentRuntimeWakeTarget can wake has rested;
 * undefined for any other, or where its backend doesn't say (#3928). */
export function agentRuntimeRestingSinceMs(value) {
  return agentRuntimeWakeTarget(value) && Number.isSafeInteger(value.restingSinceMs) && value.restingSinceMs >= 0
    ? value.restingSinceMs : undefined;
}

/** The exact operation and journal revision fence a repair or pending switch read. */
export function agentRuntimeRepairTarget(value, stage = "repair_required") {
  return record(value) && value.schemaVersion === 1 && value.state === "transitioning" &&
    value.stage === stage && isDureDomainIdV1(value.agentId) && isDureDomainIdV1(value.operationId) &&
    Number.isSafeInteger(value.journalRevision) && value.journalRevision > 0
    ? { operationId: value.operationId, expectedJournalRevision: value.journalRevision }
    : undefined;
}

/** Why a parked change's target did not start, as `kind (code)`; undefined
 * for any other observation, or one that does not say. */
export function agentRuntimeTargetFailure(value) {
  const failure = agentRuntimeRepairTarget(value) ? value.targetFailure : undefined;
  return record(failure) && typeof failure.kind === "string"
    ? `${failure.kind}${typeof failure.providerCode === "string" ? ` (${failure.providerCode})` : ""}`
    : undefined;
}

/** The check of the account's folder a parked change's new login failed,
 * when the backend names one (#3845) and this client words it; undefined for
 * any other observation, which reads as before (#2662). */
export function agentRuntimeTargetCheck(value) {
  const failure = agentRuntimeRepairTarget(value) ? value.targetFailure : undefined;
  return record(failure) && failure.kind === "credential_unavailable"
    ? preparationCheck(failure.check)
    : undefined;
}

const UNDER_WAY = new Set(["admitted", "source_stopped", "target_started"]);

/** What an agent's runtime, read once after a change's refusal left its
 * outcome unknown, says about that change (#2662, #2877). A refused login,
 * for example, comes before a newer backend admits the change, and after an
 * older one did or when the change was already admitted. `ours` says whether
 * a change under way is this one, and `done` whether a stable runtime is its
 * result, by the same checks as the change's own answer. The answer is
 * `under_way` (admitted, not finished yet), `repair_required`, `completed`,
 * `not_changed` (the source is still at the revision the change was asked
 * from, so nothing stopped or changed, and a change can still be made to it)
 * or `unknown`, such as for another change since. */
export function agentRuntimeChangeOutcome(value, { sourceRevision, ours, done }) {
  if (!record(value) || value.schemaVersion !== 1) return "unknown";
  if (value.state === "transitioning") {
    if (!ours(value)) return "unknown";
    if (value.stage === "repair_required") return "repair_required";
    return UNDER_WAY.has(value.stage) ? "under_way" : "unknown";
  }
  if (value.state === "stable" && record(value.receipt)) {
    if (done(value)) return "completed";
    return value.receipt.selectionRevision === sourceRevision ? "not_changed" : "unknown";
  }
  return agentRuntimeRestartableClosedSource(value)?.selectionRevision === sourceRevision ? "not_changed" : "unknown";
}

/** The source of the exact change the caller observed. */
export function parseAgentRuntimeIntent(value, { agentId, stage, operationId, expectedJournalRevision }) {
  return record(value) && value.schemaVersion === 1 && value.state === stage &&
    value.agentId === agentId && value.operationId === operationId &&
    value.journalRevision === expectedJournalRevision &&
    Number.isSafeInteger(value.sourceSelectionRevision) && value.sourceSelectionRevision > 0 &&
    ["native_cli", "structured_protocol"].includes(value.sourceInteractionProfile)
    ? value
    : undefined;
}

/** A stopped close retains its source selection. The backend admits it as the
 * source of an explicit successor transition, as the app's restart does,
 * unless Agent removal owns the close: `dure remove` and the app's Remove keep it
 * as a permanent fence. Older backends omit `closedBy`, and the account it ran on (#2733). */
export function agentRuntimeRestartableClosedSource(value) {
  const source = value?.source;
  return record(value) && value.schemaVersion === 1 && value.state === "closed" &&
    value.stage === "stopped" && value.closedBy !== "agent_removal" && record(source) &&
    Number.isSafeInteger(source.selectionRevision) && source.selectionRevision > 0 &&
    ["native_cli", "structured_protocol"].includes(source.interactionProfile)
    ? { selectionRevision: source.selectionRevision, interactionProfile: source.interactionProfile,
      ...(record(source.executionProfile) ? { executionProfile: source.executionProfile } : {}) }
    : undefined;
}

/** What a restart of a running or stopped Agent starts from: its selection, and
 * the model, effort and permission mode it was launched with. Undefined while it
 * rests or its runtime changes, and from a backend that doesn't say them. */
export function agentRuntimeLaunchSource(value) {
  const closed = agentRuntimeRestartableClosedSource(value);
  const receipt = value?.state === "stable" ? value.receipt : undefined;
  const launch = closed ? value.source.launchSelection : receipt;
  const interactionProfile = closed?.interactionProfile ?? receipt?.authority?.interactionProfile;
  return record(launch) && typeof launch.permissionMode === "string" &&
    ["native_cli", "structured_protocol"].includes(interactionProfile)
    ? { interactionProfile,
      selectionRevision: (closed ?? receipt).selectionRevision,
      launchSelection: { model: launch.model ?? null, effort: launch.effort ?? null, permissionMode: launch.permissionMode } }
    : undefined;
}

/** A stable Chat selection names the conversation binding that the backend's
 * recover is fenced to. Selection is not liveness: the backend relaunches only
 * a provider it no longer finds running and leaves a running one alone. */
export function agentRuntimeChatBinding(value) {
  const authority = value?.receipt?.authority;
  const binding = authority?.binding;
  return record(value) && value.schemaVersion === 1 && value.state === "stable" &&
    record(authority) && authority.interactionProfile === "structured_protocol" &&
    record(binding) && binding.schemaVersion === 1 && binding.agentId === value.receipt.agentId &&
    binding.providerId === value.receipt.providerId &&
    isDureDomainIdV1(binding.interactionSessionId) && record(binding.runtime)
    ? binding
    : undefined;
}

/** A stable Terminal selection names the Hmux Session its provider runs in,
 * and that Session's workspace. Selection is not liveness: the Session may
 * have exited since, which a lookup of that Session says. */
export function agentRuntimeTerminalSession(value) {
  const authority = value?.receipt?.authority;
  const source = authority?.authority;
  return record(value) && value.schemaVersion === 1 && value.state === "stable" &&
    record(authority) && authority.interactionProfile === "native_cli" && record(source) &&
    record(source.binding) && source.binding.agentId === value.receipt.agentId &&
    isDureDomainIdV1(source.binding.sessionId) && isDureDomainIdV1(source.runtimeWorkspaceId)
    ? { sessionId: source.binding.sessionId, workspaceId: source.runtimeWorkspaceId }
    : undefined;
}

/** Whether two provider runtime fences name the same launch. A recover
 * receipt whose fence differs from the one it was asked about relaunched
 * the provider; the same fence means nothing was started. */
export function sameAgentRuntimeFence(left, right) {
  return record(left) && record(right) && left.runtimeGeneration === right.runtimeGeneration &&
    left.providerEpoch === right.providerEpoch;
}

/** A runtime change that ends with the same Agent running again: one request
 * that stops it and starts it (`wake_after_stop`, as Update agents asks), or
 * a wake granted after a stop (`requested`). */
const RESTARTS = new Set(["wake_after_stop", "requested"]);

/** What an unfinished runtime change waits for, by its stage. */
const TRANSITION_WAITS_FOR = {
  admitted: "waiting to stop this Agent's old session",
  source_stopped: "starting this Agent's new session",
  target_started: "recording this Agent's new session",
};

/** Explain why an observation offers no actionable source, without guessing liveness. */
export function agentRuntimeSourceUnavailableReason(value, backendId) {
  const held = agentRuntimeHeldWake(value, backendId);
  if (held) return held.message;
  switch (value?.state) {
    case "unmanaged":
      return "The backend has no managed runtime selection for this Agent.";
    case "closed":
      if (value.stage !== "stopped") {
        return `Its runtime close is still in progress (operation ${value.operationId}, stage ${value.stage}). Inspect again with dure runtime get ${value.agentId}.`;
      }
      if (value.closedBy === "agent_removal") return removedSourceReason(value);
      return "This backend did not return the stopped source selection; update the backend to restart a closed Agent.";
    case "transitioning":
      if (agentRuntimeRepairTarget(value)) {
        return `A runtime change, such as an account switch, did not start its provider (operation ${value.operationId}), so nothing is running. Preview restarting this Agent as it was before that change with dure runs resume ${value.agentId}.`;
      }
      if (RESTARTS.has(value.deferredTarget?.state)) {
        return `This Agent is restarting (operation ${value.operationId}) and goes on by itself. Try again in a few seconds; dure runtime get ${value.agentId} shows when it runs.`;
      }
      return TRANSITION_WAITS_FOR[value.stage] && !record(value.deferredTarget)
        ? `A runtime change (operation ${value.operationId}) is ${TRANSITION_WAITS_FOR[value.stage]}. Dure goes on with it by itself; dure runtime get ${value.agentId} shows when it is done.`
        : `A runtime transition is in progress (operation ${value.operationId}, stage ${value.stage}). Inspect it with dure runtime get ${value.agentId} before another action.`;
    default:
      return "Inspect the Agent's current runtime with dure runtime get before choosing recovery.";
  }
}

/** Removal retains the conversation but never the Agent, so a new Agent is
 * the only way to continue it. */
function removedSourceReason(value) {
  const removed = "This Agent was stopped and removed, for example by dure remove, so it cannot restart in place. Nothing was started.";
  const resume = agentConversationResumeArgs(value.providerConversationRef, value.projectionContext);
  return resume
    ? `${removed} To continue its conversation in a new Agent, preview ${dureCommandLine(resume)}`
    : `${removed} It retained no provider conversation to continue.`;
}

/** The `dure runs resume --conversation` arguments that continue an Agent's
 * conversation in a new Agent, in the folder the Agent ran in: its project's
 * root folder, or the worktree its workspace names. Claude keeps a
 * conversation per folder, so only that folder can resume it. `newAgent` asks
 * for one although an Agent still has the conversation. */
export function agentConversationResumeArgs(conversationId, projectionContext, { newAgent = false } = {}) {
  const providerId = projectionContext?.agent?.providerId;
  const project = projectionContext?.project;
  const workspaceRoot = projectionContext?.workspace?.rootPath;
  if (![conversationId, providerId, project?.projectId].every((id) => typeof id === "string" && id.length > 0)) {
    return undefined;
  }
  return ["runs", "resume", "--conversation", conversationId, "--provider", providerId,
    ...(newAgent ? ["--new-agent"] : []), "--project", project.projectId,
    ...(typeof workspaceRoot === "string" && workspaceRoot.length > 0 && workspaceRoot !== project.rootPath
      ? ["--worktree", workspaceRoot]
      : [])];
}

/** The most processes a restart is asked to stop. The backend names no more
 * and refuses a longer list, so each of them is named to the person. */
export const MAX_BACKGROUND_PROCESSES = 16;
const START_TIME = /^\d{1,20}$/;
const PROGRAM = /^[\w.+-]{0,32}$/;
const processId = (value) => Number.isSafeInteger(value) && value > 1 && value <= 0xffff_ffff;

/** The processes a restart that ends an agent's background work stops when it
 * carries them back (#4681), as `backgroundProcesses` of
 * `agent_runtime.at_rest.inspect` names them: each with its ID, its start time
 * and its program's name, never its arguments. Undefined where the backend
 * names none, as an older one does, and for a list that can't be read whole:
 * nobody can agree to a part they don't see. `moreBackgroundProcesses` counts
 * those beside them that it doesn't stop. */
export function parseBackgroundProcesses({ backgroundProcesses: value, moreBackgroundProcesses: more }) {
  return Array.isArray(value) && value.length > 0 && value.length <= MAX_BACKGROUND_PROCESSES &&
    value.every((one) => record(one) && processId(one.processId) && typeof one.startTime === "string" && START_TIME.test(one.startTime) &&
      typeof one.program === "string" && PROGRAM.test(one.program))
    ? { backgroundProcesses: value.map(({ processId, startTime, program }) => ({ processId, startTime, program })),
      moreBackgroundProcesses: Number.isSafeInteger(more) && more > 0 ? more : 0 } : undefined;
}

/** What became of the processes a restart carried, as its answer says it:
 * those the backend stopped, those that still run although it tried, any
 * `others` it saw still run, which nobody agreed to lose, and what the
 * restarted agent is to be told. Undefined when the answer has none. */
export function parseAgreedProcesses(value) {
  const list = (some) => Array.isArray(some) &&
    some.every((one) => record(one) && processId(one.processId) && typeof one.program === "string" && PROGRAM.test(one.program));
  if (!record(value) || !list(value.stopped) || !list(value.stillRunning) || !list(value.others ?? []) ||
    typeof value.notice !== "string") return undefined;
  const named = (some) => some.map(({ processId, program }) => ({ processId, program }));
  return { stopped: named(value.stopped), stillRunning: named(value.stillRunning),
    ...(value.others?.length ? { others: named(value.others) } : {}), notice: value.notice };
}

/** Processes by program and ID, as "node (4242), zsh (4243)". */
export const processNames = (processes) =>
  processes.map(({ processId, program }) => program ? `${program} (${processId})` : String(processId)).join(", ");

const validStopProcesses = (value) => Array.isArray(value) && value.length > 0 && value.length <= MAX_BACKGROUND_PROCESSES &&
  value.every((one) => record(one) && processId(one.processId) && typeof one.startTime === "string" && START_TIME.test(one.startTime));

/** Parse destructive lifecycle input once, shared by CLI and desktop. Only
 * explicit journal/source fences are serialized, never observation metadata. */
export function agentRuntimeHibernateBody({
  agentId,
  expectedSourceRevision,
  wakeAfterStop = false,
  scheduledWorkHolds = false,
  stopBackgroundWork = false,
  stopProcesses,
  endedConversation,
}) {
  return isDureDomainIdV1(agentId) && Number.isSafeInteger(expectedSourceRevision) &&
    expectedSourceRevision > 0 && typeof wakeAfterStop === "boolean" &&
    typeof scheduledWorkHolds === "boolean" && (wakeAfterStop || !scheduledWorkHolds) &&
    typeof stopBackgroundWork === "boolean" &&
    (!stopBackgroundWork || (wakeAfterStop && !scheduledWorkHolds)) &&
    (stopProcesses === undefined || (stopBackgroundWork && validStopProcesses(stopProcesses))) &&
    (endedConversation === undefined ||
      (wakeAfterStop && !scheduledWorkHolds && !stopBackgroundWork && record(endedConversation) &&
        (endedConversation.id === null ||
          (typeof endedConversation.id === "string" && endedConversation.id.length > 0 &&
            endedConversation.id.trim() === endedConversation.id))))
    ? { schemaVersion: 1, agentId, expectedSourceRevision, ...(wakeAfterStop ? { wakeAfterStop } : {}),
        ...(scheduledWorkHolds ? { scheduledWorkHolds } : {}),
        ...(stopBackgroundWork ? { stopBackgroundWork } : {}),
        ...(stopProcesses ? { stopProcesses: stopProcesses.map(({ processId, startTime }) => ({ processId, startTime })) } : {}),
        ...(endedConversation ? { endedConversation: { id: endedConversation.id } } : {}) }
    : undefined;
}

export function agentRuntimeWakeBody({
  agentId, operationId, expectedJournalRevision, expectedProviderConversationRef, message,
}) {
  return isDureDomainIdV1(agentId) && isDureDomainIdV1(operationId) &&
    Number.isSafeInteger(expectedJournalRevision) && expectedJournalRevision > 0 &&
    (expectedProviderConversationRef === undefined ||
      (typeof expectedProviderConversationRef === "string" &&
        expectedProviderConversationRef.trim().length > 0 &&
        expectedProviderConversationRef.trim() === expectedProviderConversationRef))
    ? { schemaVersion: 1, agentId, operationId, expectedJournalRevision,
        ...(expectedProviderConversationRef === undefined ? {} : { expectedProviderConversationRef }),
        ...(message === undefined ? {} : { message }) }
    : undefined;
}

/** Parse the service's complete relation once, at the transport boundary.
 * Paths are observations; the client never reconstructs their ownership. */
function validProjectionContext(context, agentId) {
  if (!record(context)) return false;
  const { identity, agent, workspace, project } = context;
  const path = (value) => typeof value === "string" && value.length > 0;
  return context.schemaVersion === 1 &&
    hasRequiredRuntimeFields(context, ["schemaVersion", "identity", "agent", "workspace", "project"]) &&
    record(identity) && record(agent) && record(workspace) && record(project) &&
    ((identity.kind === "registered" && hasRequiredRuntimeFields(identity, ["kind"])) ||
      (identity.kind === "checkpoint_bootstrap" &&
        hasRequiredRuntimeFields(identity, ["kind", "runtimeWorkspaceId"]) &&
        isDureDomainIdV1(identity.runtimeWorkspaceId))) &&
    hasRequiredRuntimeFields(agent, ["agentId", "workspaceId", "providerId"]) &&
    hasRequiredRuntimeFields(workspace, ["workspaceId", "projectId", "rootPath"]) &&
    hasRequiredRuntimeFields(project, ["projectId", "rootPath"]) &&
    isDureDomainIdV1(agentId) && agent.agentId === agentId &&
    isDureDomainIdV1(agent.providerId) &&
    isDureDomainIdV1(agent.workspaceId) && workspace.workspaceId === agent.workspaceId &&
    isDureDomainIdV1(workspace.projectId) && project.projectId === workspace.projectId &&
    path(workspace.rootPath) && path(project.rootPath) &&
    (context.workspaceMove === undefined || validWorkspaceMove(context.workspaceMove, agentId));
}

function validWorkspaceMove(move, agentId) {
  if (!record(move) || !(isDureDomainIdV1(move.operationId) &&
    Number.isSafeInteger(move.committedSelectionRevision) && move.committedSelectionRevision > 1 &&
    typeof move.sourceRootPath === "string" && move.sourceRootPath.length > 0)) return false;
  const structured = move.sourceStructuredBinding;
  if (structured !== undefined) {
    // The provider it had then, which may not be the agent's any more (#2857).
    return move.sourceAuthority === undefined && record(structured) &&
      structured.agentId === agentId && isDureDomainIdV1(structured.providerId) &&
      isDureDomainIdV1(structured.interactionSessionId) &&
      typeof structured.providerConversationRef === "string" && structured.providerConversationRef.length > 0;
  }
  const authority = move.sourceAuthority;
  return record(authority) &&
    ["runtimeWorkspaceId", "runnerPrincipal", "runnerInstance", "hostInstanceId", "terminalEpoch"]
      .every((key) => isDureDomainIdV1(authority[key])) &&
    typeof authority.channelEpoch === "string" && /^[1-9][0-9]*$/.test(authority.channelEpoch) &&
    record(authority.binding) && authority.binding.agentId === agentId &&
    isDureDomainIdV1(authority.binding.sessionId) &&
    typeof authority.binding.providerConversationId === "string" && authority.binding.providerConversationId.length > 0;
}

/** The execution profile a switch to an account selects: `default` is the
 * provider default, anything else one registered login at one generation. */
export const agentExecutionProfile = (account, credentialGeneration) => account === "default"
  ? { kind: "provider_default" }
  : { kind: "credential_reference", reference_id: account, credential_generation: credentialGeneration };

/** Whether two execution profiles name the same login, compared field by field as the backend does. */
export const sameAgentExecutionProfile = (left, right) =>
  ["kind", "reference_id", "credential_generation"].every((field) => left?.[field] === right?.[field]);

/** A change of an agent's mode, login or launch settings, asked from
 * `sourceRevision`, as agentRuntimeChangeOutcome reads it, for `dure runs
 * switch-account` and the app alike (#2662). Unnamed targets are kept. A
 * stable runtime is its result when the next revision runs the targets: a
 * later one may be another change's. */
export const agentRuntimeSelectionChange = ({ sourceRevision, interactionProfile, executionProfile, launchSelection }) => {
  const runs = (mode, profile) => mode === interactionProfile &&
    (!executionProfile || sameAgentExecutionProfile(profile, executionProfile));
  return {
    sourceRevision,
    ours: (transition) => runs(transition.targetInteractionProfile, transition.targetExecutionProfile),
    done: ({ receipt }) => receipt.selectionRevision === sourceRevision + 1 &&
      runs(receipt.authority?.interactionProfile, receipt.executionProfile) &&
      (!launchSelection || ((receipt.model ?? null) === launchSelection.model &&
        (receipt.effort ?? null) === launchSelection.effort &&
        (launchSelection.permissionMode === undefined || receipt.permissionMode === launchSelection.permissionMode))),
  };
};

/** A restart of the running agent `receipt` describes, as
 * agentRuntimeChangeOutcome reads it: a change that starts the agent again
 * and keeps its mode and login (#3702). The backend fills in the login's
 * generation when the source records none. */
export const agentRuntimeRestartChange = ({ selectionRevision, authority, executionProfile: source }) => {
  const keeps = (mode, profile) => mode === authority?.interactionProfile && sameAgentExecutionProfile(profile,
    source?.credential_generation ? source : { ...source, credential_generation: profile?.credential_generation });
  return {
    sourceRevision: selectionRevision,
    ours: (transition) => RESTARTS.has(transition.deferredTarget?.state) &&
      keeps(transition.targetInteractionProfile, transition.targetExecutionProfile),
    done: ({ receipt }) => receipt.selectionRevision === selectionRevision + 1 &&
      keeps(receipt.authority?.interactionProfile, receipt.executionProfile),
  };
};

/** What a backend lists when it keeps a change for its Agent's rest instead
 * of refusing it while the Agent is busy (#3902). */
export const AGENT_RUNTIME_AT_REST_CAPABILITY = "agent_runtime.transition.at_rest.v1";

/** What a backend lists when a change it keeps can tell its agent to go on
 * from its limit once the change applied (#4621). */
export const AGENT_RUNTIME_AT_REST_GOES_ON_CAPABILITY = "agent_runtime.transition.at_rest.goes_on.v1";

/** What a backend lists when it keeps a move to another provider for its
 * Agent's rest (#2857). */
export const AGENT_RUNTIME_MOVE_WHEN_IDLE_CAPABILITY = "agent_runtime.transition.provider_move.when_idle.v1";

/** What `source` launches with, a waiting change's model and effort laid over
 * it: the launch selection of a request that carries that choice on. */
export const agentRuntimeLaunchSelectionWith = (choice, source) => ({
  ...source,
  ...(choice?.model && { model: choice.model.id }),
  ...(choice?.effort && { effort: choice.effort.id }),
});

/** Serialize an intent, not an observation-derived recovery plan. Omitted
 * targets inherit backend selection; explicit null model/effort reset it. */
export function agentRuntimeTransitionBody({
  agentId,
  targetInteractionProfile,
  expectedSourceRevision,
  expectedOperationId,
  expectedJournalRevision,
  sourceStopPolicy = "preserve",
  onlyIfEnded = false,
  shareConversations = false,
  targetExecutionProfile,
  targetLaunchSelection,
  targetProviderId,
  projectAccountsOverride,
  atRest,
}) {
  return {
    schemaVersion: 1,
    agentId,
    targetInteractionProfile,
    // Present only when asked for: a backend takes the field once it declares
    // `agent_runtime.transition.at_rest.v1`.
    ...(atRest === undefined ? {} : {
      atRest: {
        ...(atRest.replaces === undefined ? {} : { replaces: atRest.replaces }),
        ...(atRest.withinMs === undefined ? {} : { withinMs: atRest.withinMs }),
        // Declared as `agent_runtime.transition.at_rest.goes_on.v1`.
        ...(atRest.goesOn === true ? { goesOn: true } : {}),
      },
    }),
    ...(expectedSourceRevision === undefined ? {} : { expectedSourceRevision }),
    ...(expectedOperationId === undefined ? {} : { expectedOperationId }),
    ...(expectedJournalRevision === undefined ? {} : { expectedJournalRevision }),
    ...(sourceStopPolicy === "preserve" ? {} : { sourceStopPolicy }),
    ...(onlyIfEnded ? { onlyIfEnded } : {}),
    ...(shareConversations ? { shareConversations } : {}),
    ...(targetExecutionProfile === undefined ? {} : { targetExecutionProfile }),
    ...(targetProviderId === undefined ? {} : { targetProviderId }),
    ...(projectAccountsOverride === undefined ? {} : { projectAccountsOverride }),
    ...(targetLaunchSelection === undefined
      ? {}
      : { targetLaunchSelection: runtimeLaunchSelectionBody(targetLaunchSelection) }),
  };
}

function runtimeLaunchSelectionBody(selection) {
  return {
    ...(selection.model === null ? {} : { model: selection.model }),
    ...(selection.effort === null ? {} : { effort: selection.effort }),
    ...(selection.permissionMode === undefined
      ? {}
      : { permissionMode: selection.permissionMode }),
  };
}
