import { isProviderModelSelection, isProviderEffortSelection } from "./contracts/provider-launch-selection.mjs";
import { backendSourceSummary } from "./backend-source.mjs";
import { createHash } from "node:crypto";
import { backendCommandErrorReports } from "./backend-request-failure.mjs";
import { performBackendProfileRequest, validIntegrationFile } from "./backend-transport.mjs";
import { isDureDomainIdV1, isDureProviderConversationRefV1, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { boundedText, exactKeys, exactKeysWithOptional, record } from "./contracts/wire-validation.mjs";
import {
  PROVIDER_RUNTIME_INTEGRATION_FILE,
  integrationRequirementText,
} from "./provider-runtime-integration.mjs";
import { validProjectPath } from "./project-contract.mjs";
import { projectRootRefusal } from "./project-root-refusal.mjs";
import {
  checkoutRegistrationMatches,
  selectedCheckoutReference,
  validWorktree,
  worktreeDirectoryName,
} from "./contracts/agent-spawn-worktree.mjs";

const AGENT_SPAWN_QUERY_SCHEMA_VERSION = 1;
const DEFAULT_AGENT_SPAWN_DEADLINE_MS = 2_500;
export const DEFAULT_AGENT_SPAWN_APPLY_DEADLINE_MS = 185_000;
// Preview and status are reads; apply provisions a worktree and launches a
// provider, and its default must sit under its own cap (e4174111b raised the
// default above the single 60s cap, refusing every apply before transport).
const MAX_AGENT_SPAWN_DEADLINE_MS = 60_000;
export const MAX_AGENT_SPAWN_APPLY_DEADLINE_MS = 300_000;
const MAX_AGENT_SPAWN_OUTPUT_BYTES = 256 * 1024;
const AGENT_SPAWN_PRESENTATION_PROJECT_CAPABILITY =
  "agent_spawn.presentation_project.v1";
export const AGENT_SPAWN_PARENT_LINK_CAPABILITY = "agent_spawn.parent_link.v1";
export const AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY =
  "agent_spawn.conversation_observation.v1";
export const AGENT_SPAWN_PARENT_AGENT_CAPABILITY = "agent_spawn.parent_agent.v1";
/** The backend takes a `parentClaim` and records the claimed parent from its
 * own binding authority: the Agent and the Session that Agent runs in now. */
export const AGENT_SPAWN_PARENT_CLAIM_CAPABILITY = "agent_spawn.parent_claim.v1";
export const AGENT_SPAWN_SEND_DELIVERY_CAPABILITY = "agent_spawn.send_delivery.v1";
/** The backend records `agentNameSupplied`: the caller gave the Run's Agent
 * name, so clients title the Agent with it ahead of its runtime's title. */
const AGENT_SPAWN_AGENT_NAME_SUPPLIED_CAPABILITY = "agent_spawn.agent_name_supplied.v1";
const AGENT_SPAWN_EXISTING_CHECKOUT_PATH_CAPABILITY = "agent_spawn.existing_checkout_path.v1";
/** How dure send may reach a Run's Agent (send-delivery.mjs). */
export const AGENT_SPAWN_SEND_DELIVERIES = Object.freeze(["inbox"]);

const SHA256 = /^sha256:[a-f0-9]{64}$/;
const ROOT_ID = /^root_[a-f0-9]{32}$/;
const REPOSITORY_ID = /^repo_[a-f0-9]{32}$/;
const MAX_SETUP_COMMAND_BYTES = 4 * 1024;
const NATIVE_STAGES = ["worktree", "runtime_launch", "prompt_delivery"];
const STRUCTURED_STAGES = [
  "worktree",
  "structured_launch",
  "structured_prompt_delivery",
];
const STAGES = [...NATIVE_STAGES, ...STRUCTURED_STAGES.slice(1)];
const STATES = [
  "applying",
  "ready_to_succeed",
  "inspect_before_retry",
  "retry_required",
  "prompt_delivery_uncertain",
  "succeeded",
  "failed",
  "manual_intervention_required",
];
const PERMISSION_MODES = ["default", "auto_edit", "plan", "skip_permissions"];
// First-run prompts a provider stops at before it reads anything, including a
// prompt handed to its launch command: Claude's folder-trust prompt and
// Codex's sign-in screen.
const STARTUP_GATES = ["workspace_trust", "login"];
const PERMISSION_OVERRIDES = [
  "require_approvals",
  "auto_edit",
  "bypass_approvals",
];

function plannedStages(plan) {
  const launch = normalizedLaunch(plan);
  const stages = launch?.interactionProfile === "structured_protocol"
    ? STRUCTURED_STAGES
    : NATIVE_STAGES;
  return plan.request.promptDigest === null ? stages.slice(0, 2) : stages;
}

/** One bounded line of free-form evidence (never a token). */
function errorDetail(value) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= 1024 &&
    // eslint-disable-next-line no-control-regex
    !/[\u0000-\u001f\u007f\u2028\u2029]/.test(value)
  );
}

function safeInteger(value) {
  return Number.isSafeInteger(value) && value >= 0;
}

function canonicalJson(value) {
  if (Array.isArray(value)) return value.map(canonicalJson);
  if (!record(value)) return value;
  return Object.fromEntries(
    Object.keys(value)
      .sort()
      .map((key) => [key, canonicalJson(value[key])]),
  );
}


function validRequestFields(value, options) {
  return (
    record(value) &&
    value.schemaVersion === AGENT_SPAWN_QUERY_SCHEMA_VERSION &&
    isDureDomainIdV1(value.idempotencyKey) &&
    isDureDomainIdV1(value.providerId) &&
    isDureSlugV1(value.agentName) &&
    validWorktree(value.worktree, options) &&
    PERMISSION_MODES.includes(value.permissionMode) &&
    (value.promptDigest === null || SHA256.test(value.promptDigest)) &&
    validExecutionProfile(value.executionProfile, { allowMissing: true }) &&
    validSetupCommand(value.setupCommand) &&
    (value.model === undefined ||
      (typeof value.model === "string" && isProviderModelSelection(value.model))) &&
    (value.effort === undefined ||
      (typeof value.effort === "string" && isProviderEffortSelection(value.effort))) &&
    (value.setupCommand === undefined || value.worktree.kind === "dedicated")
  );
}

/** The exact agent Session that started a Run. */
export function validSpawnParent(value) {
  return (
    exactKeys(value, ["sessionId", "workspaceId"]) &&
    isDureDomainIdV1(value.sessionId) &&
    isDureDomainIdV1(value.workspaceId)
  );
}

const CONVERSATION_ATTENTION = new Set(["none", "approval_required", "input_required", "error"]);
const DECIMAL = /^(0|[1-9][0-9]{0,18})$/;

/** What the backend's conversation classifier says a chat agent is doing:
 *  `observed` with its activity, `stopped`, or `unavailable` when the read
 *  failed. */
function validRunConversation(value) {
  if (value?.state === "stopped") return exactKeys(value, ["state"]);
  if (value?.state === "unavailable") {
    return exactKeys(value, ["state", "errorCode"]) &&
      isDureDomainIdV1(value.errorCode);
  }
  return (
    exactKeys(value, ["state", "interactionSessionId", "timelineEpoch", "activity",
      "attention", "quiescent", "turnCompletedSequence"]) &&
    value.state === "observed" &&
    isDureDomainIdV1(value.interactionSessionId) &&
    isDureDomainIdV1(value.timelineEpoch) &&
    ["working", "waiting"].includes(value.activity) &&
    CONVERSATION_ATTENTION.has(value.attention) &&
    typeof value.quiescent === "boolean" &&
    (value.turnCompletedSequence === null ||
      (typeof value.turnCompletedSequence === "string" && DECIMAL.test(value.turnCompletedSequence)))
  );
}

export function backendObservesRunConversations(backend) {
  return backend?.profile?.expected?.capabilities?.includes(
    AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY,
  ) === true;
}

/**
 * The chat conversation a Run's agent runs on now, as the backend reads it:
 * null while the agent runs in a terminal, is between runtimes or has no
 * managed runtime. Ask only a backend that advertises the observation; an
 * older one refuses the field.
 */
export async function readRunConversation({
  backend,
  operationId,
  deadlineMs,
  requestBackend = performBackendProfileRequest,
}) {
  const response = await requestBackend(
    backend.profile,
    {
      operation: "agent_spawn.status",
      requiredCapabilities: ["agent_spawn.status", AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY],
      body: { schemaVersion: AGENT_SPAWN_QUERY_SCHEMA_VERSION, operationId, observeConversation: true },
    },
    {
      ...backend.transportOptions,
      ...(deadlineMs === undefined ? {} : { deadlineMs }),
      maxResponseBytes: MAX_AGENT_SPAWN_OUTPUT_BYTES,
    },
  );
  const conversation = response.result?.conversation ?? null;
  if (response.result?.receipt?.operationId !== operationId ||
      (conversation !== null && !validRunConversation(conversation))) {
    throw Object.assign(new Error("The backend returned an invalid Run observation."), {
      code: "runs_response_invalid",
    });
  }
  return conversation;
}

/** The Agent that started a Run when it has no terminal Session of its own
 * (a Chat agent). */
export function validSpawnParentAgent(value) {
  return exactKeys(value, ["agentId"]) && isDureDomainIdV1(value.agentId);
}

/** The agent on a computer that started a Run over its backend profile
 * (`client_outbox.v1`, #1799): that computer's outbox ID and its own Agent
 * ID. A backend records it; nothing reads it yet. */
export function validSpawnParentClient(value) {
  return exactKeys(value, ["clientId", "agentId"]) &&
    typeof value.clientId === "string" && /^[a-z0-9-]{16,64}$/.test(value.clientId) &&
    isDureDomainIdV1(value.agentId);
}

/** A Run's recorded parent — an exact Session or an Agent — in the request
 * field the backend records it under. */
export function spawnParentFields(parent) {
  if (parent === undefined) return {};
  return validSpawnParentAgent(parent) ? { parentAgent: parent } : { parent };
}

/** What a caller knows about the agent starting a Run (a parent claim): its
 * Agent, the exact Session it runs in, or both. */
export function validSpawnParentClaim(value) {
  return record(value) &&
    (value.agentId !== undefined || value.session !== undefined) &&
    Object.keys(value).every((key) => ["agentId", "session"].includes(key)) &&
    (value.agentId === undefined || isDureDomainIdV1(value.agentId)) &&
    (value.session === undefined || validSpawnParent(value.session));
}

/** A claim as the plain parent fields record it: the Session when it names
 * one, otherwise the Agent. A backend without
 * agent_spawn.parent_claim.v1 records this. */
export function reportedSpawnParent(claim) {
  return claim.session ?? { agentId: claim.agentId };
}

function backendRecordsParentClaims(backend) {
  return backend?.profile?.expected?.capabilities?.includes(AGENT_SPAWN_PARENT_CLAIM_CAPABILITY) === true;
}

/** A parent claim in the preview fields this backend reads: the claim
 * itself, or the parent an older backend records as reported. */
function spawnParentClaimFields(claim, backend) {
  if (claim === undefined) return {};
  return backendRecordsParentClaims(backend)
    ? { parentClaim: claim }
    : spawnParentFields(reportedSpawnParent(claim));
}

/** Whether a Run's request holds the parent recorded for `claim`: the
 * claimed Agent, or exactly the claimed Session where the backend recorded
 * no Agent or the claim names none. */
function recordsParentClaim(request, claim) {
  const claimedSession = request.parent !== undefined &&
    request.parent.sessionId === claim.session?.sessionId &&
    request.parent.workspaceId === claim.session?.workspaceId;
  const agentId = request.parentAgent?.agentId;
  return claim.agentId === undefined
    ? claimedSession
    : agentId === claim.agentId || (agentId === undefined && claimedSession);
}

export function validExecutionProfile(value, { allowMissing = false } = {}) {
  if (value === undefined) return allowMissing;
  if (exactKeys(value, ["kind"]) && value.kind === "provider_default") {
    return true;
  }
  return (
    exactKeys(value, ["kind", "reference_id", "credential_generation"]) &&
    value.kind === "credential_reference" &&
    isDureDomainIdV1(value.reference_id) &&
    isDureDomainIdV1(value.credential_generation)
  );
}

function normalizedExecutionProfile(value) {
  return value ?? { kind: "provider_default" };
}

function validSetupCommand(value) {
  return (
    value === undefined ||
    (typeof value === "string" &&
      value.trim().length > 0 &&
      Buffer.byteLength(value, "utf8") <= MAX_SETUP_COMMAND_BYTES &&
      ![...value].some((character) => {
        const codePoint = character.codePointAt(0);
        return (
          (codePoint <= 0x1f && character !== "\n" && character !== "\t") ||
          (codePoint >= 0x7f && codePoint <= 0x9f)
        );
      }))
  );
}

/** A send delivery needs an inbox, which only a terminal Session has. */
function validSendDelivery(value) {
  return value.sendDelivery === undefined ||
    (AGENT_SPAWN_SEND_DELIVERIES.includes(value.sendDelivery) && value.interactionPreference === "native_cli");
}

/** Recorded only when true, so a plan without it keeps its token. */
function validAgentNameSupplied(value) {
  return value.agentNameSupplied === undefined || value.agentNameSupplied === true;
}

function validNormalizedRequest(value) {
  const setupKeys = value?.setupCommand === undefined ? [] : ["setupCommand"];
  const executionProfileKeys = value?.executionProfile === undefined
    ? []
    : ["executionProfile"];
  const providerConversationKeys = value?.providerConversationRef === undefined
    ? []
    : ["providerConversationRef"];
  const modelKeys = value?.model === undefined ? [] : ["model"];
  const effortKeys = value?.effort === undefined ? [] : ["effort"];
  const interactionKeys = value?.interactionPreference === undefined
    ? []
    : ["interactionPreference"];
  const recordedKeys = ["parent", "parentAgent", "parentClient", "sendDelivery", "agentNameSupplied"]
    .filter((key) => value?.[key] !== undefined);
  return (
    exactKeys(value, [
      "schemaVersion",
      "idempotencyKey",
      "projectId",
      "providerId",
      "agentName",
      "worktree",
      ...providerConversationKeys,
      "permissionMode",
      "promptDigest",
      ...executionProfileKeys,
      ...setupKeys,
      ...modelKeys,
      ...effortKeys,
      ...interactionKeys,
      ...recordedKeys,
    ]) &&
    validRequestFields(value) &&
    (value.parent === undefined || validSpawnParent(value.parent)) &&
    (value.parentAgent === undefined || validSpawnParentAgent(value.parentAgent)) &&
    (value.parentClient === undefined || validSpawnParentClient(value.parentClient)) &&
    validSendDelivery(value) &&
    validAgentNameSupplied(value) &&
    (value.interactionPreference === undefined ||
      value.interactionPreference === "native_cli") &&
    (value.providerConversationRef === undefined ||
      value.providerConversationRef === null ||
      isDureProviderConversationRefV1(value.providerConversationRef)) &&
    isDureSlugV1(value.projectId)
  );
}

function validPreviewRequest(value) {
  if (!record(value)) return false;
  const hasProjectId = value.projectId !== undefined;
  const hasProjectPath = value.projectPath !== undefined;
  const selector = hasProjectId ? "projectId" : "projectPath";
  const setupKeys = value.setupCommand === undefined ? [] : ["setupCommand"];
  const overrideKeys = value.permissionOverride === undefined
    ? []
    : ["permissionOverride"];
  const presentationKeys = value.includePresentationProject === undefined
    ? []
    : ["includePresentationProject"];
  const interactionKeys = value.interactionPreference === undefined ? [] : ["interactionPreference"];
  const conversationKeys = value.providerConversationRef === undefined ? [] : ["providerConversationRef"];
  return (
    hasProjectId !== hasProjectPath &&
    exactKeys(value, [
      "schemaVersion",
      "idempotencyKey",
      selector,
      "providerId",
      "agentName",
      "worktree",
      ...overrideKeys,
      ...presentationKeys,
      ...interactionKeys,
      ...conversationKeys,
      "promptDigest",
      ...setupKeys,
      ...["model", "effort", "executionProfile", "parent", "parentAgent", "parentClient", "parentClaim", "sendDelivery",
        "agentNameSupplied"].filter((key) => value[key] !== undefined),
    ]) &&
    (value.providerConversationRef === undefined ||
      isDureProviderConversationRefV1(value.providerConversationRef)) &&
    (value.parent === undefined || validSpawnParent(value.parent)) &&
    (value.parentAgent === undefined || validSpawnParentAgent(value.parentAgent)) &&
    (value.parentClient === undefined || validSpawnParentClient(value.parentClient)) &&
    (value.parentClaim === undefined || validSpawnParentClaim(value.parentClaim)) &&
    validSendDelivery(value) &&
    validAgentNameSupplied(value) &&
    value.schemaVersion === AGENT_SPAWN_QUERY_SCHEMA_VERSION &&
    validExecutionProfile(value.executionProfile, { allowMissing: true }) &&
    (value.model === undefined || isProviderModelSelection(value.model)) &&
    (value.effort === undefined || isProviderEffortSelection(value.effort)) &&
    isDureDomainIdV1(value.idempotencyKey) &&
    isDureDomainIdV1(value.providerId) &&
    isDureSlugV1(value.agentName) &&
    validWorktree(value.worktree, { allowUnresolvedBase: true }) &&
    (value.permissionOverride === undefined ||
      PERMISSION_OVERRIDES.includes(value.permissionOverride)) &&
    (value.includePresentationProject === undefined ||
      value.includePresentationProject === true) &&
    (value.interactionPreference === undefined || value.interactionPreference === "native_cli") &&
    (value.promptDigest === null || SHA256.test(value.promptDigest)) &&
    validSetupCommand(value.setupCommand) &&
    (value.setupCommand === undefined || value.worktree.kind === "dedicated") &&
    (hasProjectId
      ? isDureSlugV1(value.projectId)
      : validProjectPath(value.projectPath))
  );
}

function validProviderLaunchDefaultsResolution(value) {
  return (
    exactKeys(value, [
      "schemaVersion",
      "revision",
      "fingerprint",
      "permissionOverride",
    ]) &&
    value.schemaVersion === 1 &&
    safeInteger(value.revision) &&
    SHA256.test(value.fingerprint) &&
    (value.permissionOverride === null ||
      PERMISSION_OVERRIDES.includes(value.permissionOverride))
  );
}

function validRuntimePlan(value) {
  return (
    exactKeys(value, ["runtimeKindId", "requiredCapabilities"]) &&
    isDureDomainIdV1(value.runtimeKindId) &&
    Array.isArray(value.requiredCapabilities) &&
    value.requiredCapabilities.length > 0 &&
    value.requiredCapabilities.length <= 32 &&
    value.requiredCapabilities.every(
      (item, index, values) =>
        isDureDomainIdV1(item) &&
        (index === 0 || values[index - 1] < item),
    )
  );
}

function validCanonicalLaunch(value) {
  if (
    exactKeys(value, ["interactionProfile"]) &&
    value.interactionProfile === "structured_protocol"
  ) {
    return true;
  }
  return (
    exactKeys(value, ["interactionProfile", "sessionId", "runtime"]) &&
    value.interactionProfile === "native_cli" &&
    isDureDomainIdV1(value.sessionId) &&
    validRuntimePlan(value.runtime)
  );
}

function normalizedLaunch(value) {
  if (!record(value)) return null;
  const hasCanonical = value.launch !== undefined;
  const hasLegacySession = value.sessionId !== undefined;
  const hasLegacyRuntime = value.runtime !== undefined;
  if (hasCanonical) {
    return !hasLegacySession && !hasLegacyRuntime && validCanonicalLaunch(value.launch)
      ? value.launch
      : null;
  }
  return hasLegacySession && hasLegacyRuntime &&
      isDureDomainIdV1(value.sessionId) && validRuntimePlan(value.runtime)
    ? {
        interactionProfile: "native_cli",
        sessionId: value.sessionId,
        runtime: value.runtime,
      }
    : null;
}

function validPlan(value) {
  const defaultsKeys = value?.providerLaunchDefaults === undefined
    ? []
    : ["providerLaunchDefaults"];
  const launch = normalizedLaunch(value);
  const launchKeys = value?.launch === undefined
    ? ["sessionId", "runtime"]
    : ["launch"];
  return (
    exactKeys(value, [
      "schemaVersion",
      "operationId",
      "authority",
      "request",
      "agentId",
      "workspaceId",
      ...launchKeys,
      ...defaultsKeys,
      "planToken",
    ]) &&
    value.schemaVersion === AGENT_SPAWN_QUERY_SCHEMA_VERSION &&
    isDureDomainIdV1(value.operationId) &&
    exactKeys(value.authority, [
      "backendId",
      "backendGeneration",
      "projectId",
      "rootId",
      "repositoryId",
    ]) &&
    isDureDomainIdV1(value.authority.backendId) &&
    isDureDomainIdV1(value.authority.backendGeneration) &&
    isDureSlugV1(value.authority.projectId) &&
    ROOT_ID.test(value.authority.rootId) &&
    REPOSITORY_ID.test(value.authority.repositoryId) &&
    validNormalizedRequest(value.request) &&
    value.request.projectId === value.authority.projectId &&
    isDureDomainIdV1(value.agentId) &&
    isDureDomainIdV1(value.workspaceId) &&
    launch !== null &&
    (value.providerLaunchDefaults === undefined ||
      validProviderLaunchDefaultsResolution(value.providerLaunchDefaults)) &&
    SHA256.test(value.planToken)
  );
}

function validProviderRuntimeFence(value) {
  return (
    exactKeys(value, ["runtimeGeneration", "providerEpoch"]) &&
    isDureDomainIdV1(value.runtimeGeneration) &&
    isDureDomainIdV1(value.providerEpoch)
  );
}

function validInteractionBinding(value) {
  return (
    exactKeys(value, [
      "schemaVersion",
      "interactionSessionId",
      "agentId",
      "providerId",
      "executionProfile",
      "providerConversationRef",
      "runtime",
      "timelineEpoch",
      "bindingRevision",
      "historyComplete",
      "createdAtMs",
      "updatedAtMs",
    ]) &&
    value.schemaVersion === 1 &&
    isDureDomainIdV1(value.interactionSessionId) &&
    isDureDomainIdV1(value.agentId) &&
    isDureDomainIdV1(value.providerId) &&
    validExecutionProfile(value.executionProfile) &&
    (value.providerConversationRef === null ||
      isDureProviderConversationRefV1(value.providerConversationRef)) &&
    validProviderRuntimeFence(value.runtime) &&
    isDureDomainIdV1(value.timelineEpoch) &&
    Number.isSafeInteger(value.bindingRevision) &&
    value.bindingRevision >= 1 &&
    typeof value.historyComplete === "boolean" &&
    safeInteger(value.createdAtMs) &&
    safeInteger(value.updatedAtMs) &&
    value.updatedAtMs >= value.createdAtMs
  );
}

function validStageInputs(value) {
  if (!record(value) || !STAGES.includes(value.stage)) return false;
  if (value.stage === "worktree") {
    return (
      exactKeys(value, [
        "stage",
        "workspace_id",
        "project_root_id",
        "repository_id",
        "policy",
      ]) &&
      isDureDomainIdV1(value.workspace_id) &&
      ROOT_ID.test(value.project_root_id) &&
      REPOSITORY_ID.test(value.repository_id) &&
      validWorktree(value.policy)
    );
  }
  if (value.stage === "runtime_launch") {
    const providerConversationKeys = value.provider_conversation_ref === undefined
      ? []
      : ["provider_conversation_ref"];
    const setupKeys = value.setup_command === undefined ? [] : ["setup_command"];
    const modelKeys = value.model === undefined ? [] : ["model"];
    const effortKeys = value.effort === undefined ? [] : ["effort"];
    return (
      exactKeys(value, [
        "stage",
        "agent_id",
        "workspace_id",
        "session_id",
        "runtime_kind_id",
        "provider_id",
        ...providerConversationKeys,
        "permission_mode",
        ...setupKeys,
        ...modelKeys,
        ...effortKeys,
      ]) &&
      isDureDomainIdV1(value.agent_id) &&
      isDureDomainIdV1(value.workspace_id) &&
      isDureDomainIdV1(value.session_id) &&
      isDureDomainIdV1(value.runtime_kind_id) &&
      isDureDomainIdV1(value.provider_id) &&
      (value.provider_conversation_ref === undefined ||
        value.provider_conversation_ref === null ||
        isDureProviderConversationRefV1(value.provider_conversation_ref)) &&
      PERMISSION_MODES.includes(value.permission_mode) &&
      validSetupCommand(value.setup_command) &&
      (value.model === undefined ||
        (typeof value.model === "string" && isProviderModelSelection(value.model))) &&
      (value.effort === undefined ||
        (typeof value.effort === "string" && isProviderEffortSelection(value.effort)))
    );
  }
  if (value.stage === "structured_launch") {
    const providerConversationKeys = value.provider_conversation_ref === undefined
      ? []
      : ["provider_conversation_ref"];
    return (
      exactKeys(value, [
        "stage",
        "agent_id",
        "workspace_id",
        "provider_id",
        "execution_profile",
        ...providerConversationKeys,
      ]) &&
      isDureDomainIdV1(value.agent_id) &&
      isDureDomainIdV1(value.workspace_id) &&
      isDureDomainIdV1(value.provider_id) &&
      (value.provider_conversation_ref === undefined ||
        value.provider_conversation_ref === null ||
        isDureProviderConversationRefV1(value.provider_conversation_ref)) &&
      validExecutionProfile(value.execution_profile)
    );
  }
  if (value.stage === "structured_prompt_delivery") {
    return (
      exactKeys(value, [
        "stage",
        "interaction_session_id",
        "runtime",
        "turn_id",
        "client_message_id",
        "prompt_digest",
      ]) &&
      isDureDomainIdV1(value.interaction_session_id) &&
      validProviderRuntimeFence(value.runtime) &&
      isDureDomainIdV1(value.turn_id) &&
      isDureDomainIdV1(value.client_message_id) &&
      SHA256.test(value.prompt_digest)
    );
  }
  return (
    exactKeys(value, ["stage", "session_id", "prompt_digest"]) &&
    isDureDomainIdV1(value.session_id) &&
    SHA256.test(value.prompt_digest)
  );
}

function validStageEvidence(value) {
  if (!record(value) || !STAGES.includes(value.stage)) return false;
  if (value.stage === "worktree") {
    const hasLease = value.lease !== undefined;
    return (
      exactKeys(value, [
        "stage",
        "workspace_id",
        "disposition",
        ...(hasLease ? ["lease"] : []),
      ]) &&
      isDureDomainIdV1(value.workspace_id) &&
      ["created_dure_owned", "adopted_existing"].includes(value.disposition) &&
      (!hasLease || validWorkspaceLease(value.lease, value.workspace_id))
    );
  }
  if (value.stage === "runtime_launch") {
    const launchKey = value.launch_idempotency_key === undefined
      ? []
      : ["launch_idempotency_key"];
    const launchPromptKey = value.initial_prompt_accepted === undefined
      ? []
      : ["initial_prompt_accepted"];
    const startupGateKey = value.startup_gate === undefined ? [] : ["startup_gate"];
    return (
      exactKeys(value, [
        "stage",
        "session",
        ...launchKey,
        ...launchPromptKey,
        ...startupGateKey,
      ]) &&
      validRuntimeSession(value.session) &&
      (value.launch_idempotency_key === undefined ||
        isDureDomainIdV1(value.launch_idempotency_key)) &&
      (value.initial_prompt_accepted === undefined ||
        typeof value.initial_prompt_accepted === "boolean") &&
      (value.startup_gate === undefined || validStartupGate(value.startup_gate)) &&
      // Behind a gate the provider has read nothing, so the launch prompt
      // cannot have been accepted.
      !(value.initial_prompt_accepted === true && value.startup_gate !== undefined)
    );
  }
  if (value.stage === "structured_launch") {
    return (
      exactKeys(value, ["stage", "binding"]) &&
      validInteractionBinding(value.binding)
    );
  }
  if (value.stage === "structured_prompt_delivery") {
    return (
      exactKeys(value, [
        "stage",
        "interaction_session_id",
        "runtime",
        "turn_id",
        "client_message_id",
      ]) &&
      isDureDomainIdV1(value.interaction_session_id) &&
      validProviderRuntimeFence(value.runtime) &&
      isDureDomainIdV1(value.turn_id) &&
      isDureDomainIdV1(value.client_message_id)
    );
  }
  return (
    exactKeys(value, ["stage", "session_id", "delivery_id"]) &&
    isDureDomainIdV1(value.session_id) &&
    isDureDomainIdV1(value.delivery_id)
  );
}

/**
 * The first-run gate a Run that has not succeeded is stopped at, as its
 * runtime launch recorded it: `login` (the account's login is missing or
 * expired, so Codex shows its sign-in screen or Claude fails its first turn
 * at sign-in) or `workspace_trust` (Claude's folder-trust prompt). Null for
 * a succeeded Run, whose gate was answered, and for a receipt that recorded
 * no known gate.
 */
export function stoppedAtStartupGate(receipt) {
  if (receipt?.state === "succeeded" || !Array.isArray(receipt?.completed)) return null;
  const kind = receipt.completed.find((stage) => stage?.stage === "runtime_launch")
    ?.evidence?.startup_gate?.kind;
  return STARTUP_GATES.includes(kind) ? kind : null;
}

function validStartupGate(value) {
  return (
    exactKeys(value, ["kind", "launch_prompt_carried"]) &&
    STARTUP_GATES.includes(value.kind) &&
    typeof value.launch_prompt_carried === "boolean"
  );
}

function validWorkspaceLease(value, workspaceId, branch) {
  return (
    exactKeys(value, ["lease_id", "directory_name", "retirement_id"]) &&
    value.lease_id === `workspace-lease:${workspaceId}` &&
    value.retirement_id === `workspace-retire:${workspaceId}` &&
    typeof value.directory_name === "string" &&
    value.directory_name.length > 0 &&
    Buffer.byteLength(value.directory_name, "utf8") <= 256 &&
    value.directory_name !== "." &&
    value.directory_name !== ".." &&
    !/[\/\u0000-\u001f\u007f]/u.test(value.directory_name) &&
    (branch === undefined ||
      value.directory_name === worktreeDirectoryName(branch))
  );
}

function validRuntimeSession(value) {
  return (
    exactKeys(value, [
      "sessionId",
      "workspaceId",
      "providerId",
      "runnerPrincipal",
      "runnerInstance",
      "channelEpoch",
      "hostInstanceId",
      "terminalEpoch",
    ]) &&
    isDureDomainIdV1(value.sessionId) &&
    isDureDomainIdV1(value.workspaceId) &&
    isDureDomainIdV1(value.providerId) &&
    isDureDomainIdV1(value.runnerPrincipal) &&
    isDureDomainIdV1(value.runnerInstance) &&
    isDureDomainIdV1(value.channelEpoch) &&
    isDureDomainIdV1(value.hostInstanceId) &&
    isDureDomainIdV1(value.terminalEpoch)
  );
}

function completedStructuredBinding(completed) {
  return completed.find((item) => item.evidence.stage === "structured_launch")
    ?.evidence.binding ?? null;
}

function completedRuntimeSession(completed) {
  return completed.find((item) => item.evidence.stage === "runtime_launch")
    ?.evidence.session ?? null;
}

function structuredPromptIdentity(operationId) {
  const token = createHash("sha256")
    .update(`dure.agent_spawn.structured-prompt/v1\0${operationId}`)
    .digest("hex")
    .slice(0, 24);
  return {
    turnId: `spawn-turn-${token}`,
    clientMessageId: `spawn-message-${token}`,
  };
}

function stageInputsMatchPlan(inputs, plan, completed) {
  const launch = normalizedLaunch(plan);
  if (inputs.stage === "worktree") {
    return (
      inputs.workspace_id === plan.workspaceId &&
      inputs.project_root_id === plan.authority.rootId &&
      inputs.repository_id === plan.authority.repositoryId &&
      JSON.stringify(canonicalJson(inputs.policy)) ===
        JSON.stringify(canonicalJson(plan.request.worktree))
    );
  }
  if (inputs.stage === "runtime_launch") {
    return (
      launch?.interactionProfile === "native_cli" &&
      inputs.agent_id === plan.agentId &&
      inputs.workspace_id === plan.workspaceId &&
      inputs.session_id === launch.sessionId &&
      inputs.runtime_kind_id === launch.runtime.runtimeKindId &&
      inputs.provider_id === plan.request.providerId &&
      (inputs.provider_conversation_ref ?? null) ===
        (plan.request.providerConversationRef ?? null) &&
      inputs.permission_mode === plan.request.permissionMode &&
      inputs.model === plan.request.model &&
      inputs.effort === plan.request.effort &&
      inputs.setup_command === plan.request.setupCommand
    );
  }
  if (inputs.stage === "structured_launch") {
    return (
      launch?.interactionProfile === "structured_protocol" &&
      inputs.agent_id === plan.agentId &&
      inputs.workspace_id === plan.workspaceId &&
      inputs.provider_id === plan.request.providerId &&
      (inputs.provider_conversation_ref ?? null) ===
        (plan.request.providerConversationRef ?? null) &&
      JSON.stringify(canonicalJson(inputs.execution_profile)) ===
        JSON.stringify(canonicalJson(normalizedExecutionProfile(
          plan.request.executionProfile,
        )))
    );
  }
  if (inputs.stage === "structured_prompt_delivery") {
    const binding = completedStructuredBinding(completed);
    const identity = structuredPromptIdentity(plan.operationId);
    return (
      launch?.interactionProfile === "structured_protocol" &&
      plan.request.promptDigest !== null &&
      binding !== null &&
      inputs.interaction_session_id === binding.interactionSessionId &&
      JSON.stringify(canonicalJson(inputs.runtime)) ===
        JSON.stringify(canonicalJson(binding.runtime)) &&
      inputs.turn_id === identity.turnId &&
      inputs.client_message_id === identity.clientMessageId &&
      inputs.prompt_digest === plan.request.promptDigest
    );
  }
  return (
    launch?.interactionProfile === "native_cli" &&
    plan.request.promptDigest !== null &&
    inputs.session_id === completedRuntimeSession(completed)?.sessionId &&
    inputs.prompt_digest === plan.request.promptDigest
  );
}

function stageEvidenceMatchesPlan(evidence, inputs, plan) {
  const launch = normalizedLaunch(plan);
  if (evidence.stage === "worktree") {
    return workspaceProjection(plan, evidence) !== null;
  }
  if (evidence.stage === "runtime_launch") {
    const preparedLaunchIdempotencyKey = `spawn-runtime:${plan.operationId}`;
    const effectiveLaunchIdempotencyKey = evidence.launch_idempotency_key ??
      (evidence.session.sessionId === launch?.sessionId
        ? preparedLaunchIdempotencyKey
        : null);
    return (
      launch?.interactionProfile === "native_cli" &&
      effectiveLaunchIdempotencyKey !== null &&
      (evidence.session.sessionId === launch.sessionId) ===
        (effectiveLaunchIdempotencyKey === preparedLaunchIdempotencyKey) &&
      evidence.session.workspaceId === plan.workspaceId &&
      evidence.session.providerId === plan.request.providerId &&
      (evidence.initial_prompt_accepted !== true ||
        plan.request.promptDigest !== null) &&
      (evidence.startup_gate?.launch_prompt_carried !== true ||
        plan.request.promptDigest !== null)
    );
  }
  if (evidence.stage === "structured_launch") {
    return (
      launch?.interactionProfile === "structured_protocol" &&
      evidence.binding.agentId === plan.agentId &&
      evidence.binding.providerId === plan.request.providerId &&
      JSON.stringify(canonicalJson(evidence.binding.executionProfile)) ===
        JSON.stringify(canonicalJson(normalizedExecutionProfile(
          plan.request.executionProfile,
        )))
    );
  }
  if (evidence.stage === "structured_prompt_delivery") {
    return (
      launch?.interactionProfile === "structured_protocol" &&
      plan.request.promptDigest !== null &&
      evidence.interaction_session_id === inputs.interaction_session_id &&
      JSON.stringify(canonicalJson(evidence.runtime)) ===
        JSON.stringify(canonicalJson(inputs.runtime)) &&
      evidence.turn_id === inputs.turn_id &&
      evidence.client_message_id === inputs.client_message_id
    );
  }
  return (
    launch?.interactionProfile === "native_cli" &&
    plan.request.promptDigest !== null &&
    evidence.session_id === inputs.session_id
  );
}

function workspaceProjection(plan, evidence) {
  if (evidence.workspace_id !== plan.workspaceId) return null;
  if (plan.request.worktree.kind === "existing_checkout") {
    return evidence.disposition === "adopted_existing" && evidence.lease === undefined
      ? { kind: "existing_checkout", branch: plan.request.worktree.branch,
          rootPath: plan.request.worktree.instance.canonicalPath }
      : null;
  }
  if (plan.request.worktree.kind === "project_root") {
    return evidence.disposition === "adopted_existing" &&
      evidence.lease === undefined
      ? { kind: "project_root" }
      : null;
  }
  const branch = plan.request.worktree.branch;
  return evidence.disposition === "created_dure_owned" &&
    validWorkspaceLease(evidence.lease, plan.workspaceId, branch)
    ? {
        kind: "dedicated",
        branch,
        directoryName: evidence.lease.directory_name,
      }
    : null;
}

export function agentSpawnLaunchProjection(plan, evidence) {
  if (
    !validPlan(plan) ||
    !validStageEvidence(evidence) ||
    evidence.stage !== "worktree"
  ) {
    return null;
  }
  const workspace = workspaceProjection(plan, evidence);
  const launch = normalizedLaunch(plan);
  return workspace === null || launch === null ? null : { launch, workspace };
}

function validRecovery(value, plan, completed) {
  if (!record(value)) return false;
  const expectedStage = plannedStages(plan)[completed.length];
  if (value.kind === "continue") {
    return (
      exactKeys(value, ["kind", "stage", "next_attempt"]) &&
      value.stage === expectedStage &&
      Number.isSafeInteger(value.next_attempt) &&
      value.next_attempt >= 1
    );
  }
  if (value.kind === "finish" || value.kind === "none") {
    return exactKeys(value, ["kind"]);
  }
  if (value.kind === "inspect_before_retry") {
    return (
      exactKeys(value, ["kind", "attempt", "inputs"]) &&
      Number.isSafeInteger(value.attempt) &&
      value.attempt >= 1 &&
      validStageInputs(value.inputs) &&
      value.inputs.stage === expectedStage &&
      stageInputsMatchPlan(value.inputs, plan, completed)
    );
  }
  if (value.kind === "retry_required") {
    return (
      exactKeysWithOptional(
        value,
        ["kind", "stage", "failed_attempt", "error_code", "inputs"],
        ["error_detail"],
      ) &&
      value.stage === expectedStage &&
      Number.isSafeInteger(value.failed_attempt) &&
      value.failed_attempt >= 1 &&
      isDureDomainIdV1(value.error_code) &&
      (value.error_detail === undefined || errorDetail(value.error_detail)) &&
      validStageInputs(value.inputs) &&
      value.inputs.stage === value.stage &&
      stageInputsMatchPlan(value.inputs, plan, completed)
    );
  }
  if (value.kind === "do_not_replay_prompt") {
    return (
      exactKeysWithOptional(
        value,
        ["kind", "attempt", "inputs", "error_code"],
        ["error_detail"],
      ) &&
      Number.isSafeInteger(value.attempt) &&
      value.attempt >= 1 &&
      validStageInputs(value.inputs) &&
      value.inputs.stage === "prompt_delivery" &&
      value.inputs.stage === expectedStage &&
      stageInputsMatchPlan(value.inputs, plan, completed) &&
      (value.error_code === null || isDureDomainIdV1(value.error_code)) &&
      (value.error_detail === undefined || errorDetail(value.error_detail))
    );
  }
  return false;
}

function validCompletedStage(item, index, completed, plan) {
  const stages = plannedStages(plan);
  return (
    exactKeys(item, ["stage", "attempt", "inputs", "evidence"]) &&
    item.stage === stages[index] &&
    Number.isSafeInteger(item.attempt) &&
    item.attempt >= 1 &&
    validStageInputs(item.inputs) &&
    validStageEvidence(item.evidence) &&
    item.inputs.stage === item.stage &&
    item.evidence.stage === item.stage &&
    stageInputsMatchPlan(item.inputs, plan, completed.slice(0, index)) &&
    stageEvidenceMatchesPlan(item.evidence, item.inputs, plan) &&
    (index === 0 || completed[index - 1].stage !== item.stage)
  );
}

function validProgress(value) {
  const complete = value.completed.length === plannedStages(value.plan).length;
  const recovery = value.recovery.kind;
  if (value.state === "applying") return recovery === "continue" && !complete;
  if (value.state === "ready_to_succeed") return recovery === "finish" && complete;
  if (value.state === "inspect_before_retry") {
    return recovery === "inspect_before_retry" && !complete;
  }
  if (value.state === "retry_required") {
    return recovery === "retry_required" && !complete;
  }
  if (value.state === "prompt_delivery_uncertain") {
    return recovery === "do_not_replay_prompt" && !complete;
  }
  if (value.state === "succeeded") return recovery === "none" && complete;
  return recovery === "none" && !complete;
}

function validReceipt(value) {
  return (
    exactKeysWithOptional(value, [
      "schemaVersion",
      "operationId",
      "plan",
      "state",
      "lastSequence",
      "completed",
      "recovery",
      "terminalCode",
      "createdAtMs",
      "updatedAtMs",
    ], ["checkoutRegistration"]) &&
    value.schemaVersion === AGENT_SPAWN_QUERY_SCHEMA_VERSION &&
    isDureDomainIdV1(value.operationId) &&
    validPlan(value.plan) &&
    (value.plan.request.worktree.kind !== "existing_checkout" ||
      (value.completed?.length === 0 && value.checkoutRegistration === undefined) ||
      checkoutRegistrationMatches(value.plan.request.worktree, value.checkoutRegistration)) &&
    value.plan.operationId === value.operationId &&
    STATES.includes(value.state) &&
    Number.isSafeInteger(value.lastSequence) &&
    value.lastSequence >= 1 &&
    Array.isArray(value.completed) &&
    value.completed.length <= plannedStages(value.plan).length &&
    value.completed.every((item, index, completed) =>
      validCompletedStage(item, index, completed, value.plan)
    ) &&
    validRecovery(value.recovery, value.plan, value.completed) &&
    validProgress(value) &&
    (["failed", "manual_intervention_required"].includes(value.state)
      ? isDureDomainIdV1(value.terminalCode)
      : value.terminalCode === null) &&
    safeInteger(value.createdAtMs) &&
    safeInteger(value.updatedAtMs) &&
    value.updatedAtMs >= value.createdAtMs
  );
}

function normalizedExpectedPreviewRequest(expectedRequest, projectId) {
  const normalized = { ...expectedRequest };
  delete normalized.includePresentationProject;
  if (normalized.projectPath !== undefined) {
    normalized.projectId = projectId;
    delete normalized.projectPath;
  }
  return normalized;
}

function previewRequestMatches(plan, expectedRequest) {
  const actual = plan.request;
  const resolution = plan.providerLaunchDefaults;
  if (!validProviderLaunchDefaultsResolution(resolution)) return false;
  const expectedOverride = expectedRequest.permissionOverride ?? null;
  if (resolution.permissionOverride !== expectedOverride) return false;
  const normalized = normalizedExpectedPreviewRequest(
    expectedRequest,
    actual.projectId,
  );
  const expected = {
    ...normalized,
    worktree: { ...normalized.worktree },
    executionProfile: normalizedExecutionProfile(expectedRequest.executionProfile),
    providerConversationRef: expectedRequest.providerConversationRef ?? null,
    permissionMode:
      expectedOverride === "require_approvals"
        ? "default"
        : expectedOverride === "auto_edit"
          ? "auto_edit"
          : expectedOverride === "bypass_approvals"
            ? "skip_permissions"
            : actual.permissionMode,
  };
  delete expected.permissionOverride;
  // The backend records a claimed parent from its own binding authority.
  if (expected.parentClaim !== undefined) {
    if (!recordsParentClaim(actual, expected.parentClaim)) return false;
    delete expected.parentClaim;
    Object.assign(expected, spawnParentFieldsOf(actual));
  }
  // A plan recorded before the backend recorded agentNameSupplied replays
  // without it: its key and name, matched here, say the same.
  if (actual.agentNameSupplied === undefined) delete expected.agentNameSupplied;
  if (expected.worktree?.kind === "existing_checkout" && actual.worktree?.kind === "existing_checkout") {
    if (JSON.stringify(canonicalJson(expected.worktree.reference)) !==
        JSON.stringify(canonicalJson(selectedCheckoutReference(actual.worktree)))) return false;
    expected.worktree = actual.worktree;
  }
  // The backend owns the folder's canonical form and observes its checkout,
  // as it resolves a dedicated worktree's base commit.
  if (expected.worktree?.kind === "existing_checkout_path" && actual.worktree?.kind === "existing_checkout") {
    expected.worktree = actual.worktree;
  }
  if (
    expected.worktree?.kind === "dedicated" &&
    expected.worktree.base_commit_sha === undefined &&
    actual.worktree?.kind === "dedicated"
  ) {
    expected.worktree = {
      ...expected.worktree,
      base_commit_sha: actual.worktree.base_commit_sha,
    };
  }
  return (
    JSON.stringify(canonicalJson({
      ...actual,
      executionProfile: normalizedExecutionProfile(actual.executionProfile),
    })) ===
    JSON.stringify(canonicalJson(expected))
  );
}

function parsedPresentationProject(value, plan) {
  if (
    !exactKeys(value, ["projectId", "rootId", "repositoryId", "root"]) ||
    value.projectId !== plan.authority.projectId ||
    value.rootId !== plan.authority.rootId ||
    value.repositoryId !== plan.authority.repositoryId ||
    !validProjectPath(value.root)
  ) {
    return null;
  }
  return {
    projectId: value.projectId,
    rootId: value.rootId,
    repositoryId: value.repositoryId,
    root: value.root,
  };
}

function backendPayload(value, action, expectedRequest) {
  const expectsPresentationProject =
    action === "preview" && expectedRequest.includePresentationProject === true;
  if (
    !exactKeys(value, [
      "schemaVersion",
      "receipt",
      ...(expectsPresentationProject ? ["presentationProject"] : []),
    ]) ||
    value.schemaVersion !== 1
  ) {
    return { error: "backend_agent_spawn_payload_invalid" };
  }
  if (action === "status" && value.receipt === null) return { receipt: null };
  if (!validReceipt(value.receipt)) {
    return { error: "backend_agent_spawn_payload_invalid" };
  }
  if (
    action === "preview" &&
    !previewRequestMatches(value.receipt.plan, expectedRequest)
  ) {
    return { error: "backend_agent_spawn_identity_mismatch" };
  }
  if (
    action === "apply" &&
    (value.receipt.operationId !== expectedRequest.operationId ||
      value.receipt.plan.planToken !== expectedRequest.planToken)
  ) {
    return { error: "backend_agent_spawn_identity_mismatch" };
  }
  if (action === "status" &&
      ((expectedRequest.operationId !== undefined && value.receipt.operationId !== expectedRequest.operationId) ||
       (expectedRequest.idempotencyKey !== undefined && value.receipt.plan.request.idempotencyKey !== expectedRequest.idempotencyKey))) {
    return { error: "backend_agent_spawn_identity_mismatch" };
  }
  const presentationProject = expectsPresentationProject
    ? parsedPresentationProject(value.presentationProject, value.receipt.plan)
    : null;
  if (expectsPresentationProject && presentationProject === null) {
    return { error: "backend_agent_spawn_payload_invalid" };
  }
  return {
    receipt: value.receipt,
    ...(presentationProject ? { presentationProject } : {}),
  };
}

/** The error report shape every agent spawn client prints and exits 2 on. */
export { errorReport as agentSpawnErrorReport };

const { errorReport, backendErrorReport: backendFailureReport } = backendCommandErrorReports({
  schemaVersion: AGENT_SPAWN_QUERY_SCHEMA_VERSION,
  apiVersion: "dure.agent-spawn/v1",
  kind: "dure.agent_spawn.error",
  defaultDeadlineMs: DEFAULT_AGENT_SPAWN_DEADLINE_MS,
  limits: { maxOutputBytes: MAX_AGENT_SPAWN_OUTPUT_BYTES },
});

const TERMINAL_INTEGRATION_MISSING =
  "The execution host has no Dure-managed integration for this provider's terminal sessions.";

/** The unmet requirement a current backend names, and where to look. */
function terminalIntegrationRequirement(detail) {
  if (typeof detail.requirement !== "string") return "";
  const file = validIntegrationFile(detail.integrationFile)
    ? detail.integrationFile
    : PROVIDER_RUNTIME_INTEGRATION_FILE;
  const text = integrationRequirementText(detail.requirement);
  return ` Failed check: ${detail.requirement} for ${file} in that host's Dure home` +
    `${text === null ? "" : ` (${text})`}. dure doctor on that host reports the same check.`;
}

/** Only the Dure app publishes this integration, and many hosts cannot run one. */
function terminalIntegrationGuidance(request, detail) {
  const missing = `${TERMINAL_INTEGRATION_MISSING}${terminalIntegrationRequirement(detail)}`;
  const changes = [
    ...(request.setupCommand === undefined
      ? []
      : ["remove --setup-command, which needs a terminal session"]),
    // A conversation resume needs the terminal; only a new Run can choose chat.
    ...(request.interactionPreference === "native_cli" && request.providerConversationRef === undefined
      ? ["run it with --runtime chat"]
      : []),
  ];
  return changes.length > 0
    ? `${missing} To use chat instead, ${changes.join(" and ")}, then retry this request.`
    : `${missing} Open the Dure app on that host once if it can run there, or choose a provider with a chat runtime, then retry this request.`;
}

const PROVIDER_PREFLIGHT_GUIDANCE = Object.freeze({
  provider_executable_unavailable:
    "The provider executable could not be resolved on the execution host. Install the selected provider there or fix the backend's PATH, then retry this request.",
  permission_mode_unsupported:
    "The selected provider does not support the requested permission mode. Choose another permission mode, then retry this request.",
  model_selection_unsupported:
    "The selected provider does not accept a model selection for this launch. Remove the model selection " +
    "(dure provider-defaults get shows saved defaults), then retry this request.",
  effort_selection_unsupported:
    "The selected provider does not accept an effort selection for this launch. Remove the effort selection " +
    "(dure provider-defaults get shows saved defaults), then retry this request.",
});

// Backends report the refused check as details.reasonCode since 0.2.58.
const PROVIDER_PREFLIGHT_UNNAMED =
  "The execution host refused the provider preflight but did not name the failed check. " +
  "Dure backends before 0.2.58 do not report it. Update Dure on that host, " +
  "then retry this request to see which check failed and how to fix it.";

/** A backend failure's detail with the reviewed guidance for this request. */
function spawnFailureDetail(detail, request) {
  if (detail.remoteCode === "agent_spawn_project_not_found") {
    // Older backends classified every string error as retry_same. A missing
    // registration requires an explicit catalog or selector change first.
    detail.disposition = "terminal";
    detail.message =
      "No registered project matches this selector on the selected backend. Check dure projects list. " +
      "For an unregistered directory, run dure projects register <project-id> --path <absolute-path> explicitly, " +
      "then retry with the same idempotency key. Keep the same --backend selection for every command. " +
      "--path selects a containing registered project; it does not register one.";
  }
  Object.assign(detail, projectRootRefusal(detail.remoteCode));
  if (detail.remoteCode === "agent_spawn_worktree_branch_exists") {
    detail.disposition = "terminal";
    detail.message =
      "The branch already exists in this project, so nothing was started. A Run's worktree starts a new branch: " +
      "pass --branch with a name that does not exist yet, or choose another --worktree name (its branch defaults to agent/<name>).";
  }
  // Only typed executable-resolution evidence carries setup advice. Arbitrary
  // backend text stays private and an unknown lookup never implies absence.
  if (detail.remoteCode === "agent_spawn_provider_unavailable") {
    const guidance = {
      provider_executable_not_found: "Provider executable not found on the execution host. Install the selected provider there or fix PATH, then retry this request.",
      provider_executable_not_executable: "The provider executable cannot run. Check its path and execute permissions on the execution host, then retry this request.",
      provider_executable_lookup_failed: "Dure could not inspect the provider executable on the execution host. Check path and access permissions, then retry this request.",
      provider_executable_path_missing: "PATH is unavailable on the execution host. Restore PATH, then retry this request.",
    }[detail.reasonCode];
    if (typeof guidance === "string") detail.message = guidance;
  }
  // A refused provider plan names its check with a typed failure code. Codes
  // without reviewed advice are still named rather than reported bare.
  if (detail.remoteCode === "agent_spawn_provider_preflight_failed") {
    if (typeof detail.reasonCode !== "string") {
      // Every current refusal carries the check; only an older backend omits it.
      detail.message = PROVIDER_PREFLIGHT_UNNAMED;
    } else if (detail.reasonCode === "provider_runtime_integration_unavailable") {
      detail.message = terminalIntegrationGuidance(request, detail);
    } else {
      detail.message = Object.hasOwn(PROVIDER_PREFLIGHT_GUIDANCE, detail.reasonCode)
        ? PROVIDER_PREFLIGHT_GUIDANCE[detail.reasonCode]
        : `Provider preflight check failed on the execution host: ${detail.reasonCode}.`;
    }
  }
  return detail;
}

function backendErrorReport(action, error, profile, startedAt, deadlineMs, request) {
  return backendFailureReport(action, error, profile, startedAt, deadlineMs, (detail) =>
    spawnFailureDetail(detail, request));
}

function promptDigest(prompt) {
  return typeof prompt === "string" && prompt.length > 0
    ? `sha256:${createHash("sha256").update(prompt).digest("hex")}`
    : null;
}

function validPromptHint(prompt) {
  return prompt === undefined || boundedText(prompt, 16 * 1024, { multiline: true, rejectC1: true });
}

/** The parent fields a Run's request recorded. */
function spawnParentFieldsOf(request) {
  return {
    ...(request.parent === undefined ? {} : { parent: request.parent }),
    ...(request.parentAgent === undefined ? {} : { parentAgent: request.parentAgent }),
  };
}

function previewRequest(options) {
  return {
    schemaVersion: AGENT_SPAWN_QUERY_SCHEMA_VERSION,
    idempotencyKey: options.idempotencyKey,
    ...(options.projectId === undefined ? {} : { projectId: options.projectId }),
    ...(options.projectPath === undefined
      ? {}
      : { projectPath: options.projectPath }),
    providerId: options.providerId,
    ...(options.model === undefined ? {} : { model: options.model }),
    ...(options.effort === undefined ? {} : { effort: options.effort }),
    ...(options.executionProfile === undefined ? {} : { executionProfile: options.executionProfile }),
    ...(options.interactionPreference === undefined ? {} : { interactionPreference: options.interactionPreference }),
    ...(options.providerConversationRef === undefined ? {} : { providerConversationRef: options.providerConversationRef }),
    ...options.parentFields,
    ...(options.sendDelivery === undefined ? {} : { sendDelivery: options.sendDelivery }),
    agentName: options.agentName,
    ...(options.agentNameSupplied ? { agentNameSupplied: true } : {}),
    worktree: options.worktree,
    ...(options.permissionOverride === undefined
      ? {}
      : { permissionOverride: options.permissionOverride }),
    ...(options.includePresentationProject
      ? { includePresentationProject: true }
      : {}),
    promptDigest: promptDigest(options.prompt),
    ...(options.setupCommand === undefined
      ? {}
      : { setupCommand: options.setupCommand }),
  };
}

export async function collectAgentSpawnQuery({
  action,
  projectId,
  projectPath,
  providerId,
  agentName,
  agentNameSupplied = false,
  worktree,
  permissionOverride,
  model,
  effort,
  executionProfile,
  includePresentationProject,
  interactionPreference,
  providerConversationRef,
  parent,
  sendDelivery,
  setupCommand,
  prompt,
  operationId,
  planToken,
  expectedLastSequence,
  idempotencyKey,
  backend,
  deadlineMs,
  requestBackend = performBackendProfileRequest,
  verbose = false,
} = {}) {
  const startedAt = Date.now();
  const presentationProjectSupported =
    includePresentationProject === true &&
    backend?.profile?.expected?.capabilities?.includes(
      AGENT_SPAWN_PRESENTATION_PROJECT_CAPABILITY,
    );
  // A backend that can't record that the name was given starts the Run all
  // the same; its Agent is then titled as one with a made-up name is.
  const nameSuppliedRecorded =
    agentNameSupplied === true &&
    backend?.profile?.expected?.capabilities?.includes(AGENT_SPAWN_AGENT_NAME_SUPPLIED_CAPABILITY) === true;
  const request =
    action === "preview"
      ? previewRequest({
          projectId,
          projectPath,
          providerId,
          agentName,
          agentNameSupplied: nameSuppliedRecorded,
          worktree,
          permissionOverride,
          model,
          effort,
          executionProfile,
          interactionPreference,
          providerConversationRef,
          parentFields: spawnParentClaimFields(parent, backend),
          sendDelivery,
          includePresentationProject: presentationProjectSupported,
          setupCommand,
          prompt,
          idempotencyKey,
        })
      : action === "apply"
        ? {
            schemaVersion: AGENT_SPAWN_QUERY_SCHEMA_VERSION,
            operationId,
            planToken,
            expectedLastSequence,
            prompt: prompt ?? null,
          }
        : { operationId, idempotencyKey };
  const effectiveDeadlineMs =
    deadlineMs ??
    (action === "apply"
      ? DEFAULT_AGENT_SPAWN_APPLY_DEADLINE_MS
      : DEFAULT_AGENT_SPAWN_DEADLINE_MS);
  const maxDeadlineMs =
    action === "apply"
      ? MAX_AGENT_SPAWN_APPLY_DEADLINE_MS
      : MAX_AGENT_SPAWN_DEADLINE_MS;
  const invalid =
    !["preview", "apply", "status"].includes(action) ||
    !Number.isSafeInteger(effectiveDeadlineMs) ||
    effectiveDeadlineMs < 1 ||
    effectiveDeadlineMs > maxDeadlineMs ||
    (action === "preview" &&
      (!validPreviewRequest(request) || !validPromptHint(prompt))) ||
    (action === "apply" &&
      (!isDureDomainIdV1(operationId) ||
        !SHA256.test(planToken ?? "") ||
        !Number.isSafeInteger(expectedLastSequence) ||
        expectedLastSequence < 1 ||
        !validPromptHint(prompt))) ||
    (action === "status" && ((operationId !== undefined) === (idempotencyKey !== undefined))) ||
    (action === "status" && operationId !== undefined && !isDureDomainIdV1(operationId)) ||
    (action === "status" && idempotencyKey !== undefined && !isDureDomainIdV1(idempotencyKey));
  if (invalid) {
    return errorReport(action, "agent_spawn_request_invalid", Date.now(), 0, {
      deadlineMs: effectiveDeadlineMs,
    });
  }
  const profile = backend?.profile;
  if (backend?.error || !profile) {
    return backendErrorReport(
      action,
      backend?.error,
      profile,
      startedAt,
      effectiveDeadlineMs,
      request,
    );
  }
  let response;
  try {
    response = await requestBackend(
      profile,
      {
        operation: `agent_spawn.${action}`,
        requiredCapabilities: action === "preview"
          ? [
              "agent_spawn.preview.v2",
              ...(request.includePresentationProject
                ? [AGENT_SPAWN_PRESENTATION_PROJECT_CAPABILITY]
                : []),
              ...(request.parent ? [AGENT_SPAWN_PARENT_LINK_CAPABILITY] : []),
              ...(request.parentAgent ? [AGENT_SPAWN_PARENT_AGENT_CAPABILITY] : []),
              ...(request.parentClaim ? [AGENT_SPAWN_PARENT_CLAIM_CAPABILITY] : []),
              ...(request.sendDelivery ? [AGENT_SPAWN_SEND_DELIVERY_CAPABILITY] : []),
              ...(request.agentNameSupplied ? [AGENT_SPAWN_AGENT_NAME_SUPPLIED_CAPABILITY] : []),
              ...(request.worktree.kind === "existing_checkout_path"
                ? [AGENT_SPAWN_EXISTING_CHECKOUT_PATH_CAPABILITY]
                : []),
            ]
          : [`agent_spawn.${action}`],
        body: action === "preview"
          ? request
          : action === "apply"
            ? request
            : {
                schemaVersion: AGENT_SPAWN_QUERY_SCHEMA_VERSION,
                ...(operationId !== undefined ? { operationId } : { idempotencyKey }),
              },
      },
      {
        ...backend.transportOptions,
        deadlineMs: effectiveDeadlineMs,
        maxResponseBytes: MAX_AGENT_SPAWN_OUTPUT_BYTES,
      },
    );
  } catch (error) {
    return backendErrorReport(
      action,
      error,
      profile,
      startedAt,
      effectiveDeadlineMs,
      request,
    );
  }
  const parsed = backendPayload(response.result, action, request);
  const observedAtMs = Date.now();
  const durationMs = Math.max(0, observedAtMs - startedAt);
  if (parsed.error) {
    return errorReport(action, parsed.error, observedAtMs, durationMs, {
      deadlineMs: effectiveDeadlineMs,
      profileId: profile.id,
    });
  }
  const report = {
    schemaVersion: AGENT_SPAWN_QUERY_SCHEMA_VERSION,
    apiVersion: "dure.agent-spawn/v1",
    kind: `dure.agent_spawn.${action}`,
    action,
    complete: true,
    found: parsed.receipt !== null,
    observedAtMs,
    durationMs,
    source: {
      kind: "backend_profile",
      appDaemonRequired: false,
      profileId: profile.id,
      transport: profile.transport.kind,
      backend: backendSourceSummary(response.backend, { verbose }),
    },
    limits: {
      deadlineMs: effectiveDeadlineMs,
      maxOutputBytes: MAX_AGENT_SPAWN_OUTPUT_BYTES,
    },
    receipt: parsed.receipt,
    ...(parsed.presentationProject
      ? { presentationProject: parsed.presentationProject }
      : {}),
  };
  if (Buffer.byteLength(JSON.stringify(report), "utf8") > MAX_AGENT_SPAWN_OUTPUT_BYTES) {
    return errorReport(action, "backend_agent_spawn_output_limit", observedAtMs, durationMs, {
      deadlineMs: effectiveDeadlineMs,
      profileId: profile.id,
    });
  }
  return report;
}

export function agentSpawnQueryExitCode(report) {
  if (report.kind === "dure.agent_spawn.error") return 2;
  if (report.action === "apply") {
    return report.receipt?.state === "succeeded" ? 0 : 1;
  }
  return report.found ? 0 : 1;
}

export function formatAgentSpawnQuery(report) {
  if (report.kind === "dure.agent_spawn.error") {
    return `Dure agent spawn unavailable: ${report.error.remoteCode ?? report.error.code}${report.error.message ? `\n${report.error.message}` : ""}`;
  }
  if (!report.found) return "Agent spawn receipt not found.";
  const receipt = report.receipt;
  const launch = normalizedLaunch(receipt.plan);
  const lines = [
    `operation\t${receipt.operationId}`,
    `plan\t${receipt.plan.planToken}`,
    `state\t${receipt.state}`,
    `agent\t${receipt.plan.request.agentName}`,
    `account\t${receipt.plan.request.executionProfile?.kind === "credential_reference" ? receipt.plan.request.executionProfile.reference_id : "provider_default"}`,
    ...(receipt.plan.request.parent ? [`parent\t${receipt.plan.request.parent.sessionId}`] : []),
    ...(receipt.plan.request.parentAgent ? [`parent_agent\t${receipt.plan.request.parentAgent.agentId}`] : []),
    ...(receipt.plan.request.sendDelivery ? [`send_delivery\t${receipt.plan.request.sendDelivery}`] : []),
  ];
  lines.push(
    launch?.interactionProfile === "native_cli"
      ? `session\t${launch.sessionId}`
      : "interaction\tstructured_protocol",
  );
  // A Run that stopped short says why: the gate the provider is stopped at
  // and the failure the stage recorded, so nobody has to read the JSON.
  const startupGate = receipt.completed.find((stage) => stage.stage === "runtime_launch")
    ?.evidence.startup_gate;
  if (startupGate) lines.push(`startup_gate\t${startupGate.kind}`);
  if (receipt.recovery.stage) lines.push(`stage\t${receipt.recovery.stage}`);
  if (receipt.recovery.error_code) lines.push(`error\t${receipt.recovery.error_code}`);
  if (receipt.recovery.error_detail) lines.push(`detail\t${receipt.recovery.error_detail}`);
  if (receipt.terminalCode) lines.push(`terminal\t${receipt.terminalCode}`);
  return lines.join("\n");
}
