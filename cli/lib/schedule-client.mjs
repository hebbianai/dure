import { terminalApprovalLines } from "./permission-override.mjs";
import { scheduledShutdownProvider, shutdownRefusal } from "./contracts/provider-catalog.mjs";
import { PROVIDER_PREFLIGHT_GUIDANCE } from "./agent-spawn-refusals.mjs";
import { validExecutionProfile } from "./agent-spawn-query.mjs";
import { isProviderEffortSelection, isProviderModelSelection } from "./contracts/provider-launch-selection.mjs";
import { backendCommandErrorReports } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { boundedText, exactKeys, record } from "./contracts/wire-validation.mjs";
import { validProjectPath } from "./project-contract.mjs";
import { shortIds } from "./short-id.mjs";
import { CODEX_LOGIN_UNAVAILABLE } from "./spawn-credential-refusal.mjs";
import { isScheduleChatRuntime, isScheduleRuntime, schedulePromptWait, scheduleRuntimeStatus, SCHEDULE_CLEANUP_CAPABILITY, SCHEDULE_RUNTIME_CAPABILITY } from "./contracts/schedule-runtime.mjs";

// A schedule that records the interface its runs start on (`native_cli`).
const SCHEDULE_INTERACTION_PREFERENCE_CAPABILITY = "schedule.interaction_preference_v1";
// A schedule that sends its prompt to an agent that exists (#3508). A request
// names it to save one, and to be answered with those a backend holds and
// with their occurrences.
export const SCHEDULE_AGENT_TARGET_CAPABILITY = "schedule.agent_target_v1";
const SCHEDULE_PROGRESS_CAPABILITY = "schedule.progress_v1";
const ACCOUNT_KEEPS_CAPABILITY = "account_keeps.v1";
const REMOVAL_PAUSE_CAPABILITY = "schedule.removal_pause_v1";
const BLOCK_REASONS = {
  no_turn: "no turn started within 10 minutes",
  sign_in: "sign-in required",
  usage_limit: "provider usage limit reached",
  question: "provider waiting for an answer or approval",
  folder_trust: "folder trust required",
  project_accounts: "account not allowed for this project",
  start_failed: "agent failed to start",
};

// A later backend can name a reason this client has no words for.
function validReason(reason) {
  return typeof reason === "string" && /^[a-z_]{1,64}$/.test(reason);
}

function reasonWords(reason) {
  return Object.hasOwn(BLOCK_REASONS, reason) ? BLOCK_REASONS[reason] : "reason unknown to this version of Dure";
}
const READS_A_SCHEDULE = new Set(["list", "show", "delete", "occurrences", "run_once", "inspect"]);

const SCHEDULE_CLIENT_SCHEMA_VERSION = 1;
const DEFAULT_SCHEDULE_COMMAND_DEADLINE_MS = 2_500;
const MAX_SCHEDULE_COMMAND_DEADLINE_MS = 10_000;
const MAX_SCHEDULE_ITEMS = 128;
export const MAX_SCHEDULE_OCCURRENCES = 256;
export const OCCURRENCE_LIMIT_NOTICE = `Read the newest ${MAX_SCHEDULE_OCCURRENCES} occurrences only; older Runs are not included.`;
const MAX_SCHEDULE_OUTPUT_BYTES = 256 * 1024;

const PERMISSION_MODES = new Set(["default", "skip_permissions"]);
const LAUNCH_STATES = new Set(["pending", "started", "failed"]);

// Schedule text also refuses C1 controls.
const SCHEDULE_TEXT = Object.freeze({ rejectC1: true });
const SCHEDULE_PROMPT = Object.freeze({ rejectC1: true, multiline: true });

function nonNegativeInteger(value) {
  return Number.isSafeInteger(value) && value >= 0;
}

function validRunTemplate(value, { allowProjectPath = false } = {}) {
  if (!record(value)) return false;
  const selector = value.projectPath === undefined ? "projectId" : "projectPath";
  return (
    exactKeys(value, [selector, "providerId", "prompt",
      ...(value.permissionMode === undefined ? [] : ["permissionMode"]),
      ...(value.model === undefined ? [] : ["model"]),
      ...(value.effort === undefined ? [] : ["effort"]),
      ...(value.executionProfile === undefined ? [] : ["executionProfile"]),
      ...(value.worktree === undefined ? [] : ["worktree"]),
      ...(value.interactionPreference === undefined ? [] : ["interactionPreference"]),
    ]) &&
    (selector === "projectId"
      ? isDureSlugV1(value.projectId)
      : allowProjectPath && validProjectPath(value.projectPath)) &&
    isDureDomainIdV1(value.providerId) &&
    boundedText(value.prompt, 16 * 1024, SCHEDULE_PROMPT) &&
    (value.model === undefined || isProviderModelSelection(value.model)) &&
    (value.effort === undefined || isProviderEffortSelection(value.effort)) &&
    (value.permissionMode === undefined || PERMISSION_MODES.has(value.permissionMode)) &&
    validExecutionProfile(value.executionProfile, { allowMissing: true }) &&
    validWorkspacePolicy(value.worktree) &&
    (value.interactionPreference === undefined || value.interactionPreference === "native_cli")
  );
}

function validAgentPrompt(value) {
  return exactKeys(value, ["agentId", "prompt"]) && isDureDomainIdV1(value.agentId) &&
    boundedText(value.prompt, 16 * 1024, SCHEDULE_PROMPT);
}

/** The key a schedule names its target under: `runTemplate`, the agent it
 * starts, or `agentPrompt`, the prompt it sends to one that exists. It has
 * exactly one of them. */
const targetKey = (value) => (value?.agentPrompt === undefined ? "runTemplate" : "agentPrompt");

function validTarget(value, templateOptions) {
  return targetKey(value) === "runTemplate"
    ? validRunTemplate(value.runTemplate, templateOptions)
    : validAgentPrompt(value.agentPrompt);
}

function validSchedule(value, scheduleId) {
  const deletedKeys = value?.deletedAtMs === undefined ? [] : ["deletedAtMs"];
  return (
    exactKeys(value, [
      "schemaVersion",
      "scheduleId",
      "revision",
      "name",
      "enabled",
      "expression",
      "timezone",
      targetKey(value),
      "createdAtMs",
      "updatedAtMs",
      ...(value?.autoPause === undefined ? [] : ["autoPause"]),
      ...(value?.pausedByRemoval === undefined ? [] : ["pausedByRemoval"]),
      ...deletedKeys,
    ]) &&
    value.schemaVersion === SCHEDULE_CLIENT_SCHEMA_VERSION &&
    isDureDomainIdV1(value.scheduleId) &&
    (scheduleId === undefined || value.scheduleId === scheduleId) &&
    Number.isSafeInteger(value.revision) &&
    value.revision > 0 &&
    boundedText(value.name, 256, SCHEDULE_TEXT) &&
    typeof value.enabled === "boolean" &&
    (value.pausedByRemoval === undefined || (value.pausedByRemoval === true && !value.enabled && value.autoPause === undefined)) &&
    (value.autoPause === undefined || (!value.enabled &&
      exactKeys(value.autoPause, ["reason", "atMs"]) && validReason(value.autoPause.reason) &&
      nonNegativeInteger(value.autoPause.atMs) && value.autoPause.atMs <= 8.64e15)) &&
    boundedText(value.expression, 256, SCHEDULE_TEXT) &&
    boundedText(value.timezone, 128, SCHEDULE_TEXT) &&
    validTarget(value) &&
    nonNegativeInteger(value.createdAtMs) &&
    nonNegativeInteger(value.updatedAtMs) &&
    value.updatedAtMs >= value.createdAtMs &&
    (value.deletedAtMs === undefined ||
      (nonNegativeInteger(value.deletedAtMs) &&
        value.deletedAtMs >= value.updatedAtMs))
  );
}

function validWorkspacePolicy(value) {
  return value === undefined || (exactKeys(value, ["kind"]) && value.kind === "project_root") || (
    exactKeys(value, ["kind", ...(value?.baseCommitSha === undefined ? [] : ["baseCommitSha"])]) &&
    value.kind === "dedicated" && (value.baseCommitSha === undefined || /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(value.baseCommitSha))
  );
}

function validRun(value) {
  return value === undefined || (
    exactKeys(value, ["runId", "taskId", "dispatchId", "generation", "workspaceId", "completed",
      ...(value?.blockedBy === undefined ? [] : ["blockedBy"])]) &&
    [value.runId, value.taskId, value.dispatchId, value.workspaceId].every(isDureDomainIdV1) &&
    Number.isSafeInteger(value.generation) && value.generation > 0 &&
    typeof value.completed === "boolean" &&
    (value.blockedBy === undefined || (!value.completed && isDureDomainIdV1(value.blockedBy)))
  );
}

function validCleanup(value) {
  return record(value) && isDureDomainIdV1(value.agentId) && boundedText(value.name, 1024, SCHEDULE_TEXT) &&
    (exactKeys(value, ["agentId", "name", "reason"]) && validReason(value.reason) ||
      exactKeys(value, ["agentId", "name", "revision"]) && typeof value.revision === "string" && /^[a-f0-9]{64}$/.test(value.revision));
}

/** The account a run was refused on, and the projects it is kept for. */
function validAccountKeep(value) {
  return exactKeys(value, ["account", "keptFor"]) && boundedText(value.account, 1024, SCHEDULE_TEXT) &&
    Array.isArray(value.keptFor) && value.keptFor.length > 0 &&
    value.keptFor.every((name) => boundedText(name, 1024, SCHEDULE_TEXT));
}

function validOccurrence(value, scheduleId, cleanup) {
  return (
    exactKeys(value, ["schemaVersion", "scheduleId", "scheduleRevision", "trigger", "idempotencyKey", "launchState",
      ...(value?.agentId === undefined ? [] : ["agentId"]),
      ...(validAccountKeep(value?.accountKeep) ? ["accountKeep"] : []),
      ...(cleanup && validCleanup(value?.cleanup) ? ["cleanup"] : []),
      ...(value?.blockedReason === undefined ? [] : ["blockedReason"]),
      ...(value?.operationId === undefined ? [] : ["operationId"]),
      ...(value?.errorCode === undefined ? [] : ["errorCode"]),
      ...(value?.run === undefined ? [] : ["run"]),
      ...(value?.runtime === undefined ? [] : ["runtime"]), "createdAtMs", "updatedAtMs"]) &&
    value.schemaVersion === 2 && isDureDomainIdV1(value.scheduleId) &&
    (scheduleId === undefined || value.scheduleId === scheduleId) &&
    Number.isSafeInteger(value.scheduleRevision) && value.scheduleRevision > 0 &&
    (exactKeys(value.trigger, ["kind"]) && value.trigger.kind === "manual" ||
      exactKeys(value.trigger, ["kind", "scheduledForMs"]) && value.trigger.kind === "scheduled" &&
      nonNegativeInteger(value.trigger.scheduledForMs) && value.trigger.scheduledForMs % 60_000 === 0) &&
    isDureDomainIdV1(value.idempotencyKey) && LAUNCH_STATES.has(value.launchState) &&
    (value.agentId === undefined || isDureDomainIdV1(value.agentId)) &&
    (value.blockedReason === undefined || (value.agentId === undefined && validReason(value.blockedReason))) &&
    (value.operationId === undefined || isDureDomainIdV1(value.operationId)) &&
    (value.errorCode === undefined || isDureDomainIdV1(value.errorCode)) &&
    (value.launchState === "pending" ? value.errorCode === undefined : value.launchState === "started"
      ? value.operationId !== undefined && value.errorCode === undefined : value.errorCode !== undefined) &&
    validRun(value.run) && (value.runtime === undefined || isScheduleRuntime(value.runtime)) && nonNegativeInteger(value.createdAtMs) &&
    nonNegativeInteger(value.updatedAtMs) && value.updatedAtMs >= value.createdAtMs
  );
}

function parseBackendPayload(value, action, scheduleId, cleanup) {
  if (!record(value) || value.schemaVersion !== SCHEDULE_CLIENT_SCHEMA_VERSION) {
    return { error: "backend_schedule_payload_invalid" };
  }
  if (action === "list") {
    if (
      !exactKeys(value, ["schemaVersion", "complete", "schedules"]) ||
      typeof value.complete !== "boolean" ||
      !Array.isArray(value.schedules) ||
      value.schedules.length > MAX_SCHEDULE_ITEMS ||
      value.schedules.some((item) => !validSchedule(item)) ||
      value.schedules.some(
        (item, index) => index > 0 && value.schedules[index - 1].scheduleId >= item.scheduleId,
      )
    ) {
      return { error: "backend_schedule_payload_invalid" };
    }
    return { complete: value.complete, schedules: value.schedules };
  }
  if (action === "run_once" || action === "inspect") {
    if (!exactKeys(value, ["schemaVersion", "occurrence", ...(action === "inspect" ? ["resultMarkdown"] : [])]) ||
        !validOccurrence(value.occurrence, scheduleId) ||
        (action === "inspect" && value.resultMarkdown !== null &&
          (typeof value.resultMarkdown !== "string" || !value.occurrence.run?.completed))) {
      return { error: "backend_schedule_payload_invalid" };
    }
    return { occurrence: value.occurrence, ...(action === "inspect" ? { resultMarkdown: value.resultMarkdown } : {}) };
  }
  if (action === "occurrences") {
    if (
      !exactKeys(value, ["schemaVersion", "occurrences"]) ||
      !Array.isArray(value.occurrences) ||
      value.occurrences.length > MAX_SCHEDULE_OCCURRENCES ||
      value.occurrences.some((item) => !validOccurrence(item, scheduleId, cleanup))
    ) {
      return { error: "backend_schedule_payload_invalid" };
    }
    // The backend caps the newest occurrences without telling us whether older ones exist.
    return { occurrences: value.occurrences, complete: value.occurrences.length < MAX_SCHEDULE_OCCURRENCES };
  }
  if (
    !exactKeys(value, ["schemaVersion", "schedule"]) ||
    !validSchedule(value.schedule, scheduleId) ||
    (action === "delete" && value.schedule.deletedAtMs === undefined) ||
    (action !== "delete" && value.schedule.deletedAtMs !== undefined)
  ) {
    return { error: "backend_schedule_payload_invalid" };
  }
  return { schedule: value.schedule };
}

const { errorReport, backendErrorReport } = backendCommandErrorReports({
  schemaVersion: SCHEDULE_CLIENT_SCHEMA_VERSION,
  apiVersion: "dure.schedules/v1",
  kind: "dure.schedules.error",
  defaultDeadlineMs: DEFAULT_SCHEDULE_COMMAND_DEADLINE_MS,
  limits: {
    maxItems: MAX_SCHEDULE_ITEMS,
    maxOccurrences: MAX_SCHEDULE_OCCURRENCES,
    maxOutputBytes: MAX_SCHEDULE_OUTPUT_BYTES,
  },
});
export { errorReport };

// The options of a put that describe the agent a schedule starts: with the
// prompt, that agent's template.
const NEW_AGENT_OPTIONS = ["projectId", "projectPath", "providerId", "permissionMode", "model", "effort",
  "executionProfile", "worktree", "interactionPreference"];

/** Those of `names` that `options` gives a value. */
const given = (options, names) =>
  Object.fromEntries(names.filter((name) => options[name] !== undefined).map((name) => [name, options[name]]));

/** The target a put's options name, under its key: with `agentId` the prompt
 * goes to that agent, and otherwise the options are a new agent's template. */
function targetOf(options) {
  return options.agentId === undefined
    ? { runTemplate: given(options, [...NEW_AGENT_OPTIONS, "prompt"]) }
    : { agentPrompt: given(options, ["agentId", "prompt"]) };
}

function validCommand(options) {
  const {
    action,
    deadlineMs,
    enabled,
    expectedRevision,
    expression,
    idempotencyKey,
    name,
    scheduleId,
    timezone,
  } = options;
  if (
    !["put", "list", "show", "delete", "occurrences", "run_once", "inspect"].includes(action) ||
    !Number.isSafeInteger(deadlineMs) ||
    deadlineMs < 1 ||
    deadlineMs > MAX_SCHEDULE_COMMAND_DEADLINE_MS
  ) {
    return false;
  }
  if (action === "inspect") return isDureDomainIdV1(idempotencyKey);
  if (action === "list") return scheduleId === undefined;
  if (action === "occurrences") {
    return scheduleId === undefined || isDureDomainIdV1(scheduleId);
  }
  if (!isDureDomainIdV1(scheduleId)) return false;
  if (action === "show") return true;
  if (action === "delete" || action === "run_once") {
    return (
      Number.isSafeInteger(expectedRevision) &&
      expectedRevision > 0 &&
      isDureDomainIdV1(idempotencyKey)
    );
  }
  return (
    nonNegativeInteger(expectedRevision) &&
    isDureDomainIdV1(idempotencyKey) &&
    boundedText(name, 256, SCHEDULE_TEXT) &&
    typeof enabled === "boolean" &&
    boundedText(expression, 256, SCHEDULE_TEXT) &&
    boundedText(timezone, 128, SCHEDULE_TEXT) &&
    // An agent that exists has its project, provider and model already.
    (options.agentId === undefined
      ? (options.projectId === undefined) !== (options.projectPath === undefined)
      : Object.keys(given(options, NEW_AGENT_OPTIONS)).length === 0) &&
    validTarget(targetOf(options), { allowProjectPath: true })
  );
}

function requestBody(options) {
  switch (options.action) {
    case "list":
      return { schemaVersion: SCHEDULE_CLIENT_SCHEMA_VERSION, maxItems: MAX_SCHEDULE_ITEMS };
    case "show":
      return { schemaVersion: SCHEDULE_CLIENT_SCHEMA_VERSION, scheduleId: options.scheduleId };
    case "run_once":
    case "delete":
      return {
        schemaVersion: SCHEDULE_CLIENT_SCHEMA_VERSION,
        scheduleId: options.scheduleId,
        expectedRevision: options.expectedRevision,
        idempotencyKey: options.idempotencyKey,
      };
    case "inspect":
      return { schemaVersion: 1, idempotencyKey: options.idempotencyKey };
    case "occurrences":
      return {
        schemaVersion: SCHEDULE_CLIENT_SCHEMA_VERSION,
        ...(options.scheduleId ? { scheduleId: options.scheduleId } : {}),
        maxItems: MAX_SCHEDULE_OCCURRENCES,
      };
    default:
      return {
        schemaVersion: SCHEDULE_CLIENT_SCHEMA_VERSION,
        scheduleId: options.scheduleId,
        expectedRevision: options.expectedRevision,
        idempotencyKey: options.idempotencyKey,
        name: options.name,
        enabled: options.enabled,
        ...(options.pausedByRemoval && { pausedByRemoval: true }),
        expression: options.expression,
        timezone: options.timezone,
        ...targetOf(options),
      };
  }
}

export async function collectScheduleCommand(options = {}) {
  const startedAt = Date.now();
  const normalized = {
    ...options,
    deadlineMs: options.deadlineMs ?? DEFAULT_SCHEDULE_COMMAND_DEADLINE_MS,
  };
  if (!validCommand(normalized)) {
    return errorReport(
      normalized.action,
      "backend_schedule_request_invalid",
      Date.now(),
      0,
    );
  }
  const profile = normalized.backend?.profile;
  if (normalized.backend?.error || !profile) {
    return backendErrorReport(
      normalized.action,
      normalized.backend?.error,
      profile,
      startedAt,
      normalized.deadlineMs,
    );
  }
  let response;
  const includeRuntime = ["occurrences", "inspect"].includes(normalized.action) &&
    profile.expected?.capabilities?.includes(SCHEDULE_RUNTIME_CAPABILITY);
  const progress = ["list", "show", "occurrences", "inspect"].includes(normalized.action) &&
    profile.expected?.capabilities?.includes(SCHEDULE_PROGRESS_CAPABILITY);
  const accountKeeps = ["occurrences", "inspect"].includes(normalized.action) &&
    profile.expected?.capabilities?.includes(ACCOUNT_KEEPS_CAPABILITY);
  // Saving one always names it, so a backend that can't send refuses.
  const agentTargets = normalized.action === "put" ? normalized.agentId !== undefined
    : READS_A_SCHEDULE.has(normalized.action) && profile.expected?.capabilities?.includes(SCHEDULE_AGENT_TARGET_CAPABILITY);
  try {
    response = await (normalized.requestBackend ?? performBackendProfileRequest)(
      profile,
      {
        body: { ...requestBody(normalized), ...(includeRuntime ? { includeRuntime: true } : {}) },
        operation: `schedule.${normalized.action}`,
        requiredCapabilities: [`schedule.${normalized.action}`,
          ...(includeRuntime ? [SCHEDULE_RUNTIME_CAPABILITY] : []),
          ...(agentTargets ? [SCHEDULE_AGENT_TARGET_CAPABILITY] : []),
          ...(progress ? [SCHEDULE_PROGRESS_CAPABILITY] : []),
          ...(accountKeeps ? [ACCOUNT_KEEPS_CAPABILITY] : []),
          ...(["list", "show"].includes(normalized.action) && profile.expected?.capabilities?.includes(REMOVAL_PAUSE_CAPABILITY)
            ? [REMOVAL_PAUSE_CAPABILITY] : []),
          ...(normalized.cleanup ? [SCHEDULE_CLEANUP_CAPABILITY] : []),
          ...(normalized.action === "put" && normalized.worktree?.kind === "project_root"
            ? ["schedule.worktree_project_root_v1"] : []),
          ...(normalized.action === "put" && normalized.interactionPreference !== undefined
            ? [SCHEDULE_INTERACTION_PREFERENCE_CAPABILITY] : [])],
      },
      {
        ...normalized.backend.transportOptions,
        deadlineMs: normalized.deadlineMs,
        maxResponseBytes: MAX_SCHEDULE_OUTPUT_BYTES,
      },
    );
  } catch (error) {
    return backendErrorReport(
      normalized.action,
      error,
      profile,
      startedAt,
      normalized.deadlineMs,
    );
  }
  const parsed = parseBackendPayload(
    response.result,
    normalized.action,
    normalized.scheduleId,
    normalized.cleanup,
  );
  const observedAtMs = Date.now();
  const durationMs = Math.max(0, observedAtMs - startedAt);
  if (!parsed.error && ["run_once", "inspect"].includes(normalized.action) &&
      parsed.occurrence.idempotencyKey !== normalized.idempotencyKey) {
    parsed.error = "backend_schedule_payload_invalid";
  }
  if (parsed.error) {
    return errorReport(normalized.action, parsed.error, observedAtMs, durationMs, {
      deadlineMs: normalized.deadlineMs,
      profileId: profile.id,
    });
  }
  const base = {
    schemaVersion: SCHEDULE_CLIENT_SCHEMA_VERSION,
    apiVersion: "dure.schedules/v1",
    kind: `dure.schedules.${normalized.action}`,
    action: normalized.action,
    complete: parsed.complete ?? true,
    observedAtMs,
    durationMs,
    source: {
      kind: "backend_profile",
      appDaemonRequired: false,
      profileId: profile.id,
      transport: profile.transport.kind,
      backend: response.backend,
    },
    limits: {
      deadlineMs: normalized.deadlineMs,
      maxItems: MAX_SCHEDULE_ITEMS,
      maxOccurrences: MAX_SCHEDULE_OCCURRENCES,
      maxOutputBytes: MAX_SCHEDULE_OUTPUT_BYTES,
    },
  };
  const report =
    normalized.action === "list"
      ? { ...base, schedules: parsed.schedules }
      : normalized.action === "occurrences"
        ? { ...base, occurrences: parsed.occurrences }
        : normalized.action === "run_once" || normalized.action === "inspect"
          ? { ...base, ...parsed }
          : { ...base, schedule: parsed.schedule };
  if (Buffer.byteLength(JSON.stringify(report), "utf8") > MAX_SCHEDULE_OUTPUT_BYTES) {
    return errorReport(
      normalized.action,
      "backend_schedule_output_limit",
      observedAtMs,
      durationMs,
      { deadlineMs: normalized.deadlineMs, profileId: profile.id },
    );
  }
  return report;
}

/**
 * A put that keeps every field of `schedule` except the given changes. The
 * project, provider, permission, credential, workspace policy and recorded
 * interface stay as recorded, and so does the agent of a schedule that sends
 * to one; `set` cannot change them.
 */
function scheduleUpdateCommand(schedule, changes = {}) {
  const kept = {
    action: "put",
    scheduleId: schedule.scheduleId,
    name: changes.name ?? schedule.name,
    enabled: changes.enabled ?? schedule.enabled,
    pausedByRemoval: changes.pausedByRemoval,
    expression: changes.expression ?? schedule.expression,
    timezone: changes.timezone ?? schedule.timezone,
  };
  const sent = schedule.agentPrompt;
  // A model or effort asked of it goes along, for validCommand to refuse.
  if (sent) return { ...kept, agentId: sent.agentId, prompt: changes.prompt ?? sent.prompt, model: changes.model, effort: changes.effort };
  const template = schedule.runTemplate;
  return {
    ...kept,
    projectId: template.projectId,
    providerId: template.providerId,
    prompt: changes.prompt ?? template.prompt,
    permissionMode: template.permissionMode,
    model: changes.model ?? template.model,
    effort: changes.effort ?? template.effort,
    executionProfile: template.executionProfile,
    worktree: template.worktree,
    interactionPreference: template.interactionPreference,
  };
}

/**
 * Changes an existing schedule in place. The backend owns the revision check:
 * a put against a stale `expectedRevision` is refused, and a retry with the
 * same idempotency key replays the accepted revision.
 */
export async function collectScheduleUpdate({
  changes,
  expectedRevision,
  idempotencyKey,
  scheduleId,
  ...request
}) {
  if (!Number.isSafeInteger(expectedRevision) || expectedRevision < 1) {
    return errorReport("put", "backend_schedule_request_invalid", Date.now(), 0);
  }
  const current = await collectScheduleCommand({ ...request, action: "show", scheduleId });
  if (current.kind === "dure.schedules.error") return current;
  if (current.schedule.agentPrompt && (changes.model !== undefined || changes.effort !== undefined)) {
    return errorReport("put", "backend_schedule_request_invalid", Date.now(), 0, {
      message: `${scheduleId} sends its prompt to an agent that exists, which keeps its own model and effort: ` +
        "set takes no --model or --effort for it. Nothing was changed.",
    });
  }
  return collectScheduleCommand({
    ...request,
    ...scheduleUpdateCommand(current.schedule, changes),
    expectedRevision,
    idempotencyKey,
  });
}

export function scheduleCommandExitCode(report) {
  return report.kind === "dure.schedules.error" ? 2 : 0;
}

export function formatScheduleCommand(report) {
  if (report.kind === "dure.schedules.error") {
    if (report.error.remoteCode === "model_selection_unsupported") return PROVIDER_PREFLIGHT_GUIDANCE.model_selection_unsupported;
    // What is wrong with the command's own words is said as that, not as an outage.
    if (["backend_schedule_request_invalid", "provider_service_ended"].includes(report.error.code) && report.error.message) return report.error.message;
    return `Dure schedules unavailable: ${report.error.remoteCode ?? report.error.code}`;
  }
  if (["dure.schedules.run_once", "dure.schedules.inspect"].includes(report.kind)) {
    const occurrence = report.occurrence;
    const ended = shutdownRefusal(scheduledShutdownProvider(occurrence.errorCode));
    if (ended && report.kind === "dure.schedules.run_once") return ended.message;
    const session = occurrence.runtime?.session;
    const lines = [`${occurrence.idempotencyKey} — ${occurrenceStatus(occurrence, report.source?.profileId)}`];
    if (session) {
      lines.push(`Session: ${session.sessionId}`, `Workspace: ${session.workspaceId}`);
      if (occurrence.runtime.lifecycle !== "exited") lines.push(...terminalApprovalLines(session.providerId, occurrence.runtime.permissionMode));
    }
    if (report.resultMarkdown != null) lines.push("", report.resultMarkdown);
    return lines.join("\n");
  }
  if (report.kind === "dure.schedules.occurrences") {
    if (report.occurrences.length === 0) return "No Dure schedule occurrences.";
    return [
      "SCHEDULE\tTRIGGER\tWHEN\tSTATUS\tRUN KEY\tSESSION\tWORKSPACE",
      ...report.occurrences.map((item) =>
        [
          item.scheduleId,
          item.trigger.kind,
          new Date(item.trigger.scheduledForMs ?? item.createdAtMs).toISOString(),
          occurrenceStatus(item, report.source?.profileId),
          item.idempotencyKey,
          item.runtime?.session?.sessionId ?? "-",
          item.runtime?.session?.workspaceId ?? "-",
        ].join("\t"),
      ),
      ...(report.complete === false ? [OCCURRENCE_LIMIT_NOTICE] : []),
    ].join("\n");
  }
  const schedules = report.kind === "dure.schedules.list" ? report.schedules : [report.schedule];
  const partial = report.kind === "dure.schedules.list" && report.complete === false ? ["Not all schedules are shown."] : [];
  if (schedules.length === 0) return partial[0] ?? "No Dure schedules.";
  // Project IDs as text shows them, told apart from each other (short-id.mjs).
  const project = shortIds(schedules.flatMap((item) => (item.runTemplate ? [item.runTemplate.projectId] : [])));
  return [
    "SCHEDULE\tREVISION\tSTATE\tCRON\tTIMEZONE\tPROJECT\tPROVIDER\tWORKSPACE\tNAME",
    ...schedules.map((item) =>
      [
        item.scheduleId,
        item.revision,
        item.deletedAtMs === undefined ? (item.enabled ? "enabled" : "disabled") : "deleted",
        item.expression,
        item.timezone,
        ...targetCells(item, project),
        item.name,
      ].join("\t") + pauseLine(item, report.source),
    ),
    ...(report.schedule?.enabled && !report.schedule.deletedAtMs
      ? terminalApprovalLines(report.schedule.runTemplate?.providerId, report.schedule.runTemplate?.permissionMode) : []),
    ...partial,
  ].join("\n");
}

function pauseLine(schedule, source) {
  if (schedule.deletedAtMs !== undefined || (!schedule.autoPause && !schedule.pausedByRemoval)) return "";
  const ended = shutdownRefusal(schedule.runTemplate?.providerId);
  if (ended) return `\n${schedule.scheduleId} paused. ${ended.message}`;
  const resume = `dure schedule set ${schedule.scheduleId} --expected-revision ${schedule.revision} --enabled --backend ${source.profileId}`;
  if (schedule.pausedByRemoval) return `\n${schedule.scheduleId} was paused by backend removal. Resume with ${resume}`;
  const { reason, atMs } = schedule.autoPause;
  return `\n${schedule.scheduleId} paused itself after 3 runs made no progress (${reasonWords(reason)}). Off since ${new Date(atMs).toISOString()}. Resume with ${resume}`;
}

/** A schedule's PROJECT, PROVIDER and WORKSPACE cells. One that sends to an
 * agent that exists has none of its own, and names that agent instead. */
function targetCells(schedule, project) {
  if (schedule.agentPrompt) return ["-", "-", `agent ${schedule.agentPrompt.agentId}`];
  const template = schedule.runTemplate;
  return [project(template.projectId), template.providerId,
    template.worktree?.kind === "project_root" ? "project-root (no worktree)" : "isolated worktree"];
}

// A chat runtime refuses to start a provider that has no login on its host.
const PROVIDER_LOGIN_UNAVAILABLE = new Set([
  CODEX_LOGIN_UNAVAILABLE,
  "claude_conversation_credential_unavailable",
]);

/** Why a prompt for an agent that exists waits, as that agent stands now.
 * One that names a command is given the agent's ID and the backend to name. */
const PROMPT_WAITS = {
  providerWorking: "it is working",
  inputRequired: "it has a question open",
  approvalRequired: "it has an approval open",
  signedOut: "it is signed out",
  providerError: "it is stopped at an error or a limit",
  turnFailed: "it is stopped at an error or a limit",
  asleep: (agentId, backend) => `it is asleep; if it stays so, dure runs resume ${agentId} --confirm-restart${backend} wakes it`,
  antigravitySetup: "Antigravity's first setup is still open",
  loginAtLimit: "its login is at its usage limit",
  couldNotStart: (agentId, backend) => `it couldn't be started; dure runtime get ${agentId}${backend} says why`,
  providerStarting: "it is starting",
  exitedWithoutReport: "its terminal session has ended",
  runtimeUnavailable: "its runtime is changing or does not answer",
};

/** Why a prompt for an agent that exists did not have a confirmed delivery. */
const PROMPT_FAILURES = {
  agent_conversation_turn_unconfirmed: (agent) => `Message to ${agent}: delivery is uncertain`,
  schedule_prompt_merged: (agent) => `Merged into an earlier prompt of this schedule that still waited for ${agent}`,
  schedule_prompt_withdrawn: (agent) => `Not sent: it was withdrawn from the queue of ${agent} before a turn took it`,
  schedule_prompt_outdated: (agent) => `Not sent: while it waited for ${agent}, its schedule was turned off or deleted, or came to send something else`,
  schedule_agent_ended: (agent) => `Not sent: ${agent} was ended or removed, so its schedule is off`,
  schedule_agent_not_found: (agent) => `Not sent: the backend has no ${agent} to send to, so its schedule is off`,
};

/** Where a prompt for an agent that exists stands: it starts no Run. */
function promptStatus(occurrence, backendId) {
  const agent = `agent ${occurrence.agentId}`;
  if (occurrence.launchState === "started") return `Sent to ${agent}`;
  if (occurrence.launchState === "failed") {
    return PROMPT_FAILURES[occurrence.errorCode]?.(agent) ?? `Not sent to ${agent}: ${occurrence.errorCode}`;
  }
  const waits = PROMPT_WAITS[schedulePromptWait(occurrence.runtime)];
  const why = typeof waits === "function" ? waits(occurrence.agentId, backendId ? ` --backend ${backendId}` : "") : waits;
  return `Waiting for a turn of ${agent}${why ? `: ${why}` : ""}`;
}

/** One line on where an occurrence's launch, runtime and report stand. A
 * command it names for an agent that exists selects `backendId`. */
export function occurrenceStatus(occurrence, backendId) {
  const keep = occurrence.accountKeep;
  if (typeof keep?.account === "string" && Array.isArray(keep.keptFor)) {
    return keep.account + " is kept for " + keep.keptFor.join(", ") + ".";
  }
  const ended = shutdownRefusal(scheduledShutdownProvider(occurrence.errorCode));
  if (ended) return ended.message;
  if (occurrence.agentId !== undefined) return promptStatus(occurrence, backendId);
  if (occurrence.run?.completed) return "Report received";
  const status = scheduleRuntimeStatus(occurrence.runtime);
  if (occurrence.blockedReason) {
    const detail = occurrence.launchState === "failed" || occurrence.run?.blockedBy ||
      ["signedOut", "folderWaits", "inputRequired", "approvalRequired"].includes(status);
    if (detail) {
      const limit = status === "inputRequired" && occurrence.blockedReason === "usage_limit"
        ? `${BLOCK_REASONS.usage_limit}. ` : "";
      return `Blocked: ${limit}${runStatus(occurrence, status)}`;
    }
    const inspect = isScheduleChatRuntime(occurrence.runtime) ? inspectRun(occurrence) : "";
    return `Blocked: ${reasonWords(occurrence.blockedReason)}${inspect}`;
  }
  return runStatus(occurrence, status);
}

function inspectRun({ operationId }) {
  return operationId ? `; inspect with dure runs show ${operationId}` : "";
}

function runStatus(occurrence, runtimeStatus) {
  if (occurrence.run?.blockedBy) return "Awaiting decision";
  if (occurrence.launchState === "failed") {
    if (occurrence.errorCode === "model_selection_unsupported") return PROVIDER_PREFLIGHT_GUIDANCE.model_selection_unsupported;
    if (occurrence.errorCode === "antigravity_first_setup_open") return "Not started: Antigravity's first setup is still open";
    if (occurrence.errorCode === "schedule_claude_project_trust_required") return "Not started: Claude doesn't trust its folder. Run it again while Dure is open there, and Dure asks the person";
    if (occurrence.errorCode === "agent_spawn_folder_not_trusted") return "Not started: the person didn't trust its folder in Dure";
    if (occurrence.errorCode === "schedule_skipped_folder_question") return "Skipped: an earlier run was waiting for the person's answer about its folder";
    if (PROVIDER_LOGIN_UNAVAILABLE.has(occurrence.errorCode)) {
      const prefix = occurrence.blockedReason ? "" : "Start blocked: ";
      return `${prefix}the provider is not signed in on the backend host; sign in there with the provider's CLI (see dure accounts --help), then run again`;
    }
    // A launch that got past preview has a Run record naming the failed stage.
    return `Start failed: ${occurrence.errorCode}${inspectRun(occurrence)}`;
  }
  if (occurrence.launchState === "pending") {
    if (runtimeStatus !== "folderWaits") return "Queued";
    const { folder } = occurrence.runtime;
    return `Waiting for the person to answer in Dure whether to trust ${folder === undefined ? "its folder" : JSON.stringify(folder)}`;
  }
  if (isScheduleChatRuntime(occurrence.runtime)) {
    const inspect = inspectRun(occurrence);
    // A backend that predates chat status names only the runtime.
    if (!occurrence.runtime.conversation) return `Started on the chat runtime${inspect}; awaiting report`;
    return `${{
      providerWorking: "Working",
      chatIdle: "Idle",
      inputRequired: "Waiting for input",
      approvalRequired: "Waiting for approval",
      signedOut: "Signed out",
      turnFailed: "Turn failed",
    }[runtimeStatus]} on the chat runtime${inspect}; awaiting report`;
  }
  if (runtimeStatus) return {
    runtimeUnavailable: "Runtime status unavailable; awaiting report",
    asleep: "Asleep after idle; no report received; wake with dure runtime wake",
    stopped: "Stopped; no report received",
    exitedWithoutReport: "Provider exited; no report received",
    inputRequired: "Waiting for input; awaiting report",
    signedOut: "Signed out; waiting for a sign-in or an account switch; awaiting report",
    approvalRequired: "Waiting for approval; awaiting report",
    providerError: "Provider needs attention; awaiting report",
    providerStarting: "Provider starting; inspect session for startup prompts",
    providerWorking: "Working; awaiting report",
    providerWaiting: "Provider waiting; inspect session; awaiting report",
  }[runtimeStatus];
  return occurrence.run ? "Awaiting report" : "Started; awaiting report";
}
