import { agentProgress } from "./agent-progress.mjs";
import { preparationCheck, resumeLoginFailure } from "./contracts/agent-login-failures.mjs";
import { boundedText, record } from "./contracts/wire-validation.mjs";
import { sessionHostBuild } from "./session-host-build.mjs";
import { SESSION_QUERY_SCHEMA_VERSION } from "./contracts/sessions-list.mjs";

export { SESSION_QUERY_SCHEMA_VERSION };
const MAX_ID_BYTES = 512;
const MAX_PATH_BYTES = 4_096;
const DECIMAL = /^(?:0|[1-9][0-9]*)$/;

/** Wire identity text, bounded in UTF-16 code units. */
export function boundedString(value, maximum = MAX_ID_BYTES) {
  return boundedText(value, maximum, { unit: "utf16" });
}

export function decimal(value) {
  return boundedString(value, 32) && DECIMAL.test(value);
}

function decimalAtMost(value, maximum) {
  return decimal(value) && decimal(maximum) && BigInt(value) <= BigInt(maximum);
}

function workingDirectory(value, generation, outputSequence) {
  if (
    !record(value) ||
    value.terminal_epoch !== generation.terminalEpoch ||
    !decimalAtMost(value.observed_through_output_seq, outputSequence) ||
    !boundedString(value.path, MAX_PATH_BYTES) ||
    !["launch_fallback", "osc7", "process_inspection"].includes(value.source)
  ) {
    return null;
  }
  return {
    path: value.path,
    terminalEpoch: value.terminal_epoch,
    observedThroughOutputSeq: value.observed_through_output_seq,
    source: value.source,
  };
}

// Agent prompts the person's input holds back, such as inbox messages, counted
// once each by the Host, and since when (Unix ms). openedByEnter: what their
// Enter opened in the terminal holds them, not unsent text. Only beside a
// running agent; anything malformed is absent rather than a failed row.
function heldPrompts(value, lifecycle) {
  if (
    lifecycle !== "running" ||
    !record(value) ||
    !decimal(value.count) ||
    !decimal(value.since_unix_ms) ||
    !Number.isSafeInteger(Number(value.count)) ||
    !Number.isSafeInteger(Number(value.since_unix_ms)) ||
    Number(value.count) < 1
  ) {
    return null;
  }
  return {
    count: Number(value.count),
    sinceMs: Number(value.since_unix_ms),
    ...(value.opened_by_enter === true ? { openedByEnter: true } : {}),
  };
}

// Why the provider's last turn ended on an API error, as its adapter reported
// it to the Host (Claude reports its 5-hour, weekly and per-model limits as
// rate_limit). The Host keeps it only beside that error episode at a waiting
// prompt; any other pairing, or a reason this client does not know, is absent.
const TURN_FAILURES = new Set(["usage_limit", "rate_limit", "provider_error"]);

function turnFailure(value) {
  return TURN_FAILURES.has(value.turn_failure) &&
    value.lifecycle === "running" &&
    value.activity === "waiting" &&
    value.attention === "error" &&
    value.attention_id !== null
    ? value.turn_failure
    : null;
}

// Gates a provider can be stopped at that a person must answer: the sign-in
// its adapter reported, or Claude's one-time Code Mode question, the only wait
// a Host raises as first_run_prompt. A gate rides only beside the running
// input request it arrived with. A Host that predates the reason says neither.
function startupGate(value) {
  if (value.lifecycle !== "running" || value.attention !== "input_required") return null;
  if (value.startup_gate === "login") return "login";
  return value.input_reason === "first_run_prompt" ? "code_mode" : null;
}

// What became of the first prompt a Host was given before its agent could take
// one. A state or a reason this client does not know says nothing: the agent
// is never called unprompted on a guess.
const LET_GO_REASONS = new Set(["person_prompt", "agent_exited", "write_failed"]);

/** `{ state }` of a first prompt its Host held (`held`, `written`, `let_go`),
 * with the `reason` of one it let go, or null where the Host says none that
 * this client knows. */
export function freshPrompt(value) {
  if (value?.state === "held" || value?.state === "written") return { state: value.state };
  return value?.state === "let_go" && LET_GO_REASONS.has(value.reason) ? { state: "let_go", reason: value.reason } : null;
}

/** Whether the provider is stopped at its sign-in, missing or expired, as
 * its Host reports it. It runs nothing and holds prompts until a person signs
 * in or account recovery moves the conversation to another account. */
export function isSignedOut(state) {
  return state?.startupGate === "login";
}

/** Why the provider stopped and goes on only once someone acts, as the backend
 * reads the same facts: the reason its adapter gave for the turn that failed,
 * null for an error without one, or the sign-in it is stopped at, where Codex
 * can stop before any turn. Undefined when it did not stop that way. */
export function settledStopReason(state) {
  if (isSignedOut(state)) return "authentication_failed";
  return state?.lifecycle === "running" && state.activity === "waiting" && state.attention === "error"
    ? state.turnFailure ?? null
    : undefined;
}

const INPUT_REASONS = new Set(["terminal_dialog", "resume_choice", "held_prompts", "first_run_prompt", "start_held"]);
const PROGRAM_STATUS_STATES = new Set(["idle", "working", "blocked", "done", "error"]);
const PROGRAM_STATUS_BLOCKED_KINDS = new Set(["permission", "question", "auth"]);
const PROGRAM_STATUS_APP = /^[A-Za-z0-9_.+-]{1,32}$/;
const PROGRAM_STATUS_MESSAGE_MAX_BYTES = 2048;
// Hmux rejects control characters and invisible formatting in projected text.
const PROGRAM_STATUS_NONDISPLAYABLE = /[\p{Cc}\p{Cf}]/u;

// The terminal program's own status report (OSC 7501), kept only beside a
// running agent. Anything malformed is absent rather than dropping the state.
function programStatus(value, lifecycle) {
  if (lifecycle !== "running" || !record(value) || !PROGRAM_STATUS_STATES.has(value.state)) {
    return null;
  }
  const { state, blocked_kind, app, message } = value;
  if (
    (blocked_kind !== undefined &&
      (state !== "blocked" || !PROGRAM_STATUS_BLOCKED_KINDS.has(blocked_kind))) ||
    (app !== undefined && (typeof app !== "string" || !PROGRAM_STATUS_APP.test(app))) ||
    (message !== undefined &&
      (typeof message !== "string" ||
        message.length === 0 ||
        Buffer.byteLength(message, "utf8") > PROGRAM_STATUS_MESSAGE_MAX_BYTES ||
        PROGRAM_STATUS_NONDISPLAYABLE.test(message)))
  ) {
    return null;
  }
  return {
    state,
    ...(blocked_kind === undefined ? {} : { blockedKind: blocked_kind }),
    ...(app === undefined ? {} : { app }),
    ...(message === undefined ? {} : { message }),
  };
}

function turnTimes(state, compactingSinceMs, quietSinceMs, backgroundWork) {
  if (state.lifecycle !== "running") return {};
  if (Number.isSafeInteger(compactingSinceMs) && compactingSinceMs > 0) return { compactingSinceMs };
  return state.activity === "working" && state.attention === "none" && !backgroundWork &&
    Number.isSafeInteger(quietSinceMs) && quietSinceMs > 0 ? { quietSinceMs } : {};
}

// Project the Host's observation; terminal output and client state never infer it.
function agentRuntimeState(value, generation, outputSequence, live) {
  if (
    !record(value) ||
    value.terminal_epoch !== generation.terminalEpoch ||
    !decimalAtMost(value.observed_through_output_seq, outputSequence) ||
    !decimal(value.revision) ||
    !decimal(value.turn_completed_count) ||
    !["starting", "running", "exited"].includes(value.lifecycle) ||
    !["working", "waiting"].includes(value.activity) ||
    !["none", "input_required", "approval_required", "error"].includes(value.attention) ||
    !(value.attention_id === null || boundedString(value.attention_id)) ||
    !["provider_event", "orchestration_event", "controller_input", "process_lifecycle"].includes(value.source)
  ) {
    return null;
  }
  const program = programStatus(value.program_status, value.lifecycle);
  return {
    terminalEpoch: value.terminal_epoch,
    revision: value.revision,
    observedThroughOutputSeq: value.observed_through_output_seq,
    lifecycle: value.lifecycle,
    activity: value.activity,
    attention: value.attention,
    attentionId: value.attention_id,
    source: value.source,
    ...turnTimes(value, value.compacting_since_unix_ms, live ? value.quiet_since_unix_ms : undefined, value.background_work),
    turnCompletedCount: value.turn_completed_count,
    // Why the Host itself says a person is needed, where no provider reported it.
    ...(INPUT_REASONS.has(value.input_reason) ? { inputReason: value.input_reason } : {}),
    ...(agentProgress(value.progress) ? { progress: agentProgress(value.progress) } : {}),
    // The turn ended and the prompt accepts input; background work keeps it busy.
    ...(value.background_work === true && value.activity === "working" ? { backgroundWork: true } : {}),
    ...(program ? { programStatus: program } : {}),
    ...(heldPrompts(value.held_prompts, value.lifecycle)
      ? { heldPrompts: heldPrompts(value.held_prompts, value.lifecycle) }
      : {}),
    ...(turnFailure(value) ? { turnFailure: turnFailure(value) } : {}),
    ...(startupGate(value) ? { startupGate: startupGate(value) } : {}),
    ...(freshPrompt(value.fresh_prompt) ? { freshPrompt: freshPrompt(value.fresh_prompt) } : {}),
    ...(value.lifecycle === "running" &&
      Number.isSafeInteger(value.limit_menu_since_unix_ms) &&
      value.limit_menu_since_unix_ms > 0
      ? { limitMenuSinceMs: value.limit_menu_since_unix_ms }
      : {}),
  };
}

/** The account an execution profile runs on, as listings name it: the
 * provider's own sign-in is provider_default; otherwise the profile's account,
 * or the first of `fallbacks` a record names. Null when none does. */
export function accountReference(executionProfile, ...fallbacks) {
  if (executionProfile?.kind === "provider_default") return "provider_default";
  return [executionProfile?.reference_id, ...fallbacks].find((value) => boundedString(value)) ?? null;
}

// Why a Chat turn failed: every reason the backend keeps for one.
const CHAT_TURN_FAILURES = new Set([
  ...TURN_FAILURES, "authentication_failed", "context_window_exceeded", "runtime_replaced",
]);

const CHAT_LIFECYCLE = new Set(["starting", "running", "exited"]);
const ATTENTION = new Set(["none", "input_required", "approval_required", "error"]);

// Whether work a Chat runtime's provider started still runs after its turn
// ended, as the backend asked the provider: true only beside working, as a
// Host reports it, and false when the provider says none does. Absent when
// the provider can't say, during a turn and from backends that predate it.
function chatBackgroundWork(value) {
  if (value.backgroundWork === false) return { backgroundWork: false };
  return value.backgroundWork === true && value.activity === "working" ? { backgroundWork: true } : {};
}

// The messages that wait in a Chat's queue, and since when the oldest does
// (Unix ms). Absent when none waits and from backends that predate it.
function chatQueuedInputs({ queuedInputs: queued, lifecycle, activity, attention, turnCompletedSequence }) {
  if (!record(queued) || ![queued.count, queued.sinceMs].every((value) => Number.isSafeInteger(value) && value > 0)) {
    return {};
  }
  const queuedInputs = { count: queued.count, sinceMs: queued.sinceMs };
  if (queued.turnCompletedWhileWaiting === true && lifecycle === "running" &&
      activity === "working" && attention === "none" && turnCompletedSequence !== "0") {
    queuedInputs.turnCompletedWhileWaiting = true;
  }
  return { queuedInputs };
}

// The Chat runtime that runs in a live Session, as the backend that runs it
// reads the runtime's committed conversation: its Agent and the name the
// backend records for it, the account it was started on and what it is doing.
// Anything malformed is absent rather than a failed row; a name that is not
// text, or one from a backend that predates it, is null. So are why its last
// turn failed and when the limit it stopped at resets, which ride only beside
// the error it waits on.
function chatRuntime(value) {
  if (
    !record(value) ||
    !boundedString(value.agentId) ||
    !boundedString(value.interactionSessionId) ||
    !boundedString(value.timelineEpoch) ||
    !CHAT_LIFECYCLE.has(value.lifecycle) ||
    !["working", "waiting"].includes(value.activity) ||
    !ATTENTION.has(value.attention) ||
    !(value.attentionId === undefined || boundedString(value.attentionId)) ||
    !decimal(value.turnCompletedSequence) ||
    !record(value.executionProfile)
  ) {
    return null;
  }
  const account = accountReference(value.executionProfile);
  if (account === null) return null;
  const failed = value.attention === "error";
  const resetsAtMs = value.limitResetsAtMs;
  return {
    agentId: value.agentId,
    name: boundedString(value.name) ? value.name : null,
    interactionSessionId: value.interactionSessionId,
    timelineEpoch: value.timelineEpoch,
    lifecycle: value.lifecycle,
    activity: value.activity,
    attention: value.attention,
    attentionId: value.attentionId ?? null,
    turnFailure: failed && CHAT_TURN_FAILURES.has(value.turnFailure) ? value.turnFailure : null,
    // The Agent's own login its backend could not start it on, while a
    // prompt waits for it: only a code a Resume names for that (#2662).
    reasonCode: failed && resumeLoginFailure(value.reasonCode) ? value.reasonCode : null,
    // Beside it, the check of the account's folder that login failed, when
    // it names one this client words.
    reasonCheck: failed && resumeLoginFailure(value.reasonCode) ? preparationCheck(value.reasonCheck) ?? null : null,
    limitResetsAtMs: failed && Number.isSafeInteger(resetsAtMs) && resetsAtMs > 0 ? resetsAtMs : null,
    // The model or group of models that limit is for.
    limitModels: failed && boundedString(value.limitModels) ? value.limitModels : null,
    turnCompletedSequence: value.turnCompletedSequence,
    accountReference: account,
    ...turnTimes(value, value.compactingSinceMs, value.quietSinceMs, value.backgroundWork),
    ...chatBackgroundWork(value),
    ...chatQueuedInputs(value),
  };
}

/** What a row's Agent is doing. A Chat runtime's provider runs in a Session
 * whose Host is never told when a turn starts, so the runtime's conversation
 * says it there (chatRuntime); every other row reads its Host. */
export function sessionAgentState(session) {
  return session.chatRuntime ?? session.runtime?.agentRuntimeState ?? null;
}

// The Host measures semantic idle only while the provider reports a quiet
// prompt: waiting, nothing to answer, no background work. Any other state with
// an age is inconsistent, so the age is dropped rather than shown as idle.
function semanticIdleMs(value, state, observedAtMs) {
  if (
    !decimal(value) ||
    !Number.isSafeInteger(Number(value)) ||
    Number(value) > observedAtMs ||
    state?.lifecycle !== "running" ||
    state.activity !== "waiting" ||
    state.attention !== "none" ||
    state.attentionId !== null ||
    state.backgroundWork === true ||
    !["provider_event", "orchestration_event"].includes(state.source)
  ) {
    return null;
  }
  return value;
}

const MAX_U32 = 0xffff_ffff;

// What the Host last measured for the provider's process tree: percent of one
// logical CPU over its window (two busy cores read 200) and the live
// processes in the tree, the provider included. Malformed reads as unknown.
function processLoad(value) {
  const count = (field, minimum) =>
    Number.isSafeInteger(field) && field >= minimum && field <= MAX_U32;
  if (
    !record(value) ||
    !count(value.cpu_percent, 0) ||
    !count(value.process_count, 1) ||
    !count(value.window_ms, 1)
  ) {
    return null;
  }
  return {
    cpuPercent: value.cpu_percent,
    processCount: value.process_count,
    windowMs: value.window_ms,
  };
}

const SESSION_HEALTH = new Set([
  "healthy",
  "stale_transport",
  "incompatible_protocol",
  "exited",
  "generation_changed",
  "unprobed",
]);
const SESSION_CLASS = new Set(["managed", "standalone"]);
const SESSION_LIFECYCLE = new Set(["ready", "exited"]);
const EFFECTIVE_LIFECYCLE = new Set([
  "ready",
  "stale",
  "incompatible",
  "exited",
  "unprobed",
]);
const SESSION_FAILURE_PHASE = new Set([
  "conversation_identity",
  "provider_runtime",
]);
const SESSION_FAILURE_EXIT_KIND = new Set([
  "normal",
  "usage_limit",
  "authentication_failed",
  "provider_error",
  "signaled",
]);
const SESSION_FAILURE_CODE = /^[a-z][a-z0-9_]{2,127}$/;
// Hmux's bounds for a provider exit diagnostic's stderr tail
// (hmux_session_protocol::provider_exit_diagnostic).
const PROVIDER_EXIT_STDERR_MAX_BYTES = 8 * 1024;
const PROVIDER_EXIT_STDERR_MAX_LINES = 32;
const PROVIDER_EXIT_SIGNAL = /^SIG[A-Z0-9]{1,13}$/;
export const GENERATION_FIELDS = Object.freeze([
  ["runnerPrincipal", "runner_principal"],
  ["runnerInstance", "runner_instance"],
  ["channelEpoch", "channel_epoch"],
  ["hostInstanceId", "host_instance_id"],
  ["terminalEpoch", "terminal_epoch"],
]);

function processDescriptor(value) {
  if (
    !record(value) ||
    !Number.isSafeInteger(value.process_id) ||
    value.process_id < 1 ||
    !boundedString(value.start_marker, 256)
  ) {
    return null;
  }
  return { pid: value.process_id, startMarker: value.start_marker };
}

function runtimeGeneration(value) {
  const generation = {};
  for (const [projected, source] of GENERATION_FIELDS) {
    if (!boundedString(value[source], 256)) return null;
    generation[projected] = value[source];
  }
  return generation;
}

export function sameGeneration(left, right) {
  return GENERATION_FIELDS.every(
    ([projected]) => left[projected] === right[projected],
  );
}

export function projectedGeneration(value) {
  if (!record(value)) return null;
  const generation = {};
  for (const [field] of GENERATION_FIELDS) {
    if (!boundedString(value[field], 256)) return null;
    generation[field] = value[field];
  }
  return generation;
}

function conversationIdentity(value, session, generation, outputSequence) {
  if (!record(value)) return null;
  const projected = {
    sessionId: value.session_id,
    workspaceId: value.workspace_id,
    runnerPrincipal: value.runner_principal,
    runnerInstance: value.runner_instance,
    channelEpoch: value.channel_epoch,
    hostInstanceId: value.host_instance_id,
    terminalEpoch: value.terminal_epoch,
  };
  if (
    projected.sessionId !== session.session_id ||
    projected.workspaceId !== session.workspace_id ||
    !sameGeneration(generation, projected) ||
    !boundedString(value.provider_id, 128) ||
    (session.provider_id !== undefined && value.provider_id !== session.provider_id) ||
    !boundedString(value.conversation_id, MAX_ID_BYTES) ||
    !decimal(value.revision) ||
    // A probe can offer conversation identity independently of the runtime
    // and directory projections that supply an output sequence.
    !(outputSequence === undefined ? decimal(value.observed_through_output_seq)
      : decimalAtMost(value.observed_through_output_seq, outputSequence)) ||
    !["launch_request", "provider_event"].includes(value.source)
  ) {
    return null;
  }
  return {
    ...projected,
    revision: value.revision,
    observedThroughOutputSeq: value.observed_through_output_seq,
    providerId: value.provider_id,
    conversationId: value.conversation_id,
    source: value.source,
  };
}

function recoveredPresentation(value) {
  if (value === null || value === undefined) return null;
  if (
    !record(value) ||
    !boundedString(value.source_session_id) ||
    !boundedString(value.source_host_instance_id, 256) ||
    !boundedString(value.source_terminal_epoch, 256) ||
    !decimal(value.source_sequence_through) ||
    !decimal(value.captured_unix_ms) ||
    typeof value.truncated !== "boolean"
  ) {
    return null;
  }
  return {
    sourceSessionId: value.source_session_id,
    sourceHostInstanceId: value.source_host_instance_id,
    sourceTerminalEpoch: value.source_terminal_epoch,
    sourceSequenceThrough: value.source_sequence_through,
    capturedUnixMs: value.captured_unix_ms,
    truncated: value.truncated,
  };
}

function normalizedSessionExitKind(value) {
  if (value === "usagelimit") return "usage_limit";
  if (value === "authenticationfailed") return "authentication_failed";
  if (value === "providererror") return "provider_error";
  return value;
}

// How the program a provider ran ended, which only an exact read of a session
// carries: its status or signal and its last stderr lines. A malformed one is
// absent rather than a failed row.
function providerExitDiagnostic(value) {
  if (
    !record(value) ||
    (value.exit_code !== null && !Number.isSafeInteger(value.exit_code)) ||
    (value.signal !== null &&
      !(typeof value.signal === "string" && PROVIDER_EXIT_SIGNAL.test(value.signal))) ||
    !(
      value.stderr_tail === "" ||
      boundedText(value.stderr_tail, PROVIDER_EXIT_STDERR_MAX_BYTES, {
        multiline: true,
        rejectC1: true,
      })
    ) ||
    value.stderr_tail.split("\n").length > PROVIDER_EXIT_STDERR_MAX_LINES ||
    typeof value.stderr_truncated !== "boolean"
  ) {
    return null;
  }
  return {
    exitCode: value.exit_code,
    signal: value.signal,
    stderrTail: value.stderr_tail,
    stderrTruncated: value.stderr_truncated,
  };
}

function sessionFailure(value, session, generation) {
  if (value === null || value === undefined) return undefined;
  if (
    !record(value) ||
    value.session_id !== session.session_id ||
    value.workspace_id !== session.workspace_id ||
    value.terminal_epoch !== generation.terminalEpoch ||
    !boundedString(value.correlation_id, 256) ||
    !boundedString(value.code, 128) ||
    !SESSION_FAILURE_CODE.test(value.code) ||
    !SESSION_FAILURE_PHASE.has(value.phase) ||
    !boundedString(value.summary, 512) ||
    !SESSION_FAILURE_EXIT_KIND.has(value.exit_kind) ||
    (value.exit_code !== null && !Number.isSafeInteger(value.exit_code)) ||
    !decimal(value.occurred_unix_ms) ||
    value.retry_posture !== "never" ||
    !record(session.exit) ||
    normalizedSessionExitKind(session.exit.kind) !== value.exit_kind ||
    session.exit.exit_code !== value.exit_code
  ) {
    return null;
  }
  return {
    correlationId: value.correlation_id,
    sessionId: value.session_id,
    workspaceId: value.workspace_id,
    terminalEpoch: value.terminal_epoch,
    code: value.code,
    phase: value.phase,
    summary: value.summary,
    exitKind: value.exit_kind,
    exitCode: value.exit_code,
    occurredUnixMs: value.occurred_unix_ms,
    retryPosture: value.retry_posture,
    providerDiagnostic: providerExitDiagnostic(value.provider_diagnostic),
  };
}

// These fields describe the foreground process observed by the Host, not the
// transport used by this client to reach that Host.
function processObservation(value, generation, outputSequence) {
  if (
    !record(value) ||
    value.terminal_epoch !== generation.terminalEpoch ||
    !decimalAtMost(value.observed_through_output_seq, outputSequence) ||
    value.source !== "process_inspection"
  ) {
    return null;
  }
  return {
    terminalEpoch: value.terminal_epoch,
    observedThroughOutputSeq: value.observed_through_output_seq,
    source: value.source,
  };
}

function executionLocation(value, generation, outputSequence) {
  const observation = processObservation(value, generation, outputSequence);
  if (!observation || !record(value.location)) return null;
  if (value.location.kind === "local") {
    return { ...observation, location: { kind: "local" } };
  }
  if (value.location.kind === "ssh" && boundedString(value.location.target)) {
    return { ...observation, location: { kind: "ssh", target: value.location.target } };
  }
  return null;
}

function agentIdentity(value, generation, outputSequence) {
  const observation = processObservation(value, generation, outputSequence);
  // An observed ordinary shell has agent: null; a missing observation is unknown.
  if (!observation || !(value.agent === null || boundedString(value.agent, 128))) {
    return null;
  }
  return { ...observation, agent: value.agent };
}

function livenessState(health) {
  if (health === "healthy") return "alive";
  if (health === "exited") return "exited";
  return "unknown";
}

// Both an exact probe and a catalog row can carry these Host observations.
// Directory and idle time retain the same generation and output fences.
export function projectSessionObservation(value, generation, observedAtMs) {
  const exactGeneration = value.health === "healthy" || value.health === "exited";
  const directory = exactGeneration
    ? workingDirectory(value.workingDirectory, generation, value.output_seq)
    : null;
  const runtimeState = exactGeneration
    ? agentRuntimeState(value.agentRuntimeState, generation, value.output_seq, value.health === "healthy")
    : null;
  // Only a live generation can be idle now; an exited one carries no age.
  const idleMs = value.health === "healthy"
    ? semanticIdleMs(value.semanticIdleMs, runtimeState, observedAtMs)
    : null;
  const idleSinceMs = idleMs === null ? null : observedAtMs - Number(idleMs);
  return {
    directory, runtimeState, idleMs, idleSinceMs,
    conversation: exactGeneration
      ? conversationIdentity(value.providerConversationIdentity, value, generation, value.output_seq)
      : null,
    liveness: {
      state: livenessState(value.health),
      health: value.health,
      exactGeneration,
      manifestLifecycle: value.manifestLifecycle ?? null,
      effectiveLifecycle: value.effectiveLifecycle,
      observedAtMs,
    },
  };
}

export function projectSession(value, observedAtMs) {
  if (
    !record(value) ||
    value.schema_version !== 1 ||
    !boundedString(value.session_id) ||
    !boundedString(value.workspace_id) ||
    !SESSION_CLASS.has(value.session_class) ||
    !SESSION_LIFECYCLE.has(value.lifecycle) ||
    !boundedString(value.provider_id, 128) ||
    !decimal(value.output_seq) ||
    !SESSION_HEALTH.has(value.health) ||
    !SESSION_LIFECYCLE.has(value.manifestLifecycle) ||
    !EFFECTIVE_LIFECYCLE.has(value.effectiveLifecycle)
  ) {
    return null;
  }
  const generation = runtimeGeneration(value);
  const hostProcess = processDescriptor(value.host_process);
  const providerProcess = processDescriptor(value.provider_process);
  if (!generation || !hostProcess || !providerProcess) return null;
  const { liveness, directory, runtimeState, idleMs, idleSinceMs, conversation } =
    projectSessionObservation(value, generation, observedAtMs);
  const { exactGeneration } = liveness;
  const recovered = exactGeneration
    ? recoveredPresentation(value.recoveredPresentation)
    : null;
  const failure = exactGeneration
    ? sessionFailure(value.failure, value, generation)
    : undefined;
  if (failure === null) return null;
  // Like idle age, only a live generation can hold messages now.
  const held = value.health === "healthy" ? runtimeState?.heldPrompts ?? null : null;
  // ...and only a live generation has a process tree to measure.
  const load = value.health === "healthy" ? processLoad(value.processLoad) : null;
  // ...and only a live generation runs a Chat runtime.
  const chat = value.health === "healthy" ? chatRuntime(value.chatRuntime) : null;
  return {
    schemaVersion: SESSION_QUERY_SCHEMA_VERSION,
    sessionId: value.session_id,
    workspaceId: value.workspace_id,
    conversationId: conversation?.conversationId ?? null,
    forkedFrom: null,
    cwd: directory?.path ?? null,
    idleSinceMs,
    heldPrompts: held,
    processLoad: load,
    // How it stands against the installed build is the listing's to say.
    hostBuild: sessionHostBuild(value.host_build_version),
    fieldSources: {
      conversationId: conversation ? "hmux_host" : "unavailable",
      forkedFrom: "unavailable",
      cwd: directory ? "hmux_host" : "unavailable",
      idleSinceMs: idleMs === null ? "unavailable" : "hmux_host",
      heldPrompts: held === null ? "unavailable" : "hmux_host",
      processLoad: load === null ? "unavailable" : "hmux_host",
    },
    provider: {
      id: value.provider_id,
      pid: providerProcess.pid,
      process: providerProcess,
    },
    failure: failure ?? null,
    chatRuntime: chat,
    liveness,
    runtime: {
      source: "hmux_host",
      sessionClass: value.session_class,
      generation,
      hostProcess,
      providerProcess,
      outputSequence: value.output_seq,
      workingDirectory: directory,
      agentRuntimeState: runtimeState,
      semanticIdleMs: idleMs,
      executionLocation: exactGeneration
        ? executionLocation(value.executionLocation, generation, value.output_seq)
        : null,
      agentIdentity: exactGeneration
        ? agentIdentity(value.agentIdentity, generation, value.output_seq)
        : null,
      conversationIdentity: conversation,
      recoveredPresentation: recovered,
    },
  };
}
