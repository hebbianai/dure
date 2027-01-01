import { managedRehostFinishCommand } from "./managed-rehost-identity.mjs";
import { randomUUID } from "node:crypto";
import { refuseSharingByAgent } from "./account-conversation-sharing.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { BACKEND_WORKFLOW_DEADLINE_MS, performBackendProfileRequest } from "./backend-transport.mjs";
import { normalizeBackgroundWork, scheduledUntold } from "./background-work-summary.mjs";
import { isDureBackendProfileIdV1, isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import {
  agentExecutionProfile,
  agentRuntimeHeldWake,
  agentRuntimeHibernateBody,
  agentRuntimeChangeOutcome,
  agentRuntimeIdleConfigureBody,
  agentRuntimeRepairTarget,
  AGENT_RUNTIME_AT_REST_CAPABILITY,
  agentRuntimeTerminalSession,
  agentRuntimeTargetCheck,
  agentRuntimeTargetFailure,
  agentRuntimeTransitionBody,
  agentRuntimeWakeBody,
  agentRuntimeRestingSinceMs,
  agentRuntimeWakeTarget,
  parseAgentRuntimeInspectionEnvelope,
  parseAgentRuntimeIntent,
  parseAgentRuntimeIdleInspection,
  parseRuntimeReclamation,
  parseAgentRuntimeTransitionEnvelope,
  parseAgentRuntimeWaitingEnvelope,
  parseBackgroundProcesses,
  sameAgentExecutionProfile,
} from "./contracts/agent-runtime.mjs";
import { agentDisplayName, agentMayRunOn, matchingAgents } from "./client-registry.mjs";
import { heldWake as heldRefusal } from "./contracts/conversation-writer-reasons.mjs";
import { hasLaunchSelection, invalidLaunchSelection } from "./run-launch-selection.mjs";
import { ownLoginFailure } from "./contracts/agent-login-failures.mjs";
import { continuedMessage, namedAgent, openHolder, withAgentId } from "./run-reference.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { wakeManagedRuntime } from "./managed-runtime-recovery.mjs";
import { ownLoginPending, parkedCheckWords, refusalLabel, withSourceBusyGuidance,
  withSwitchTargetGuidance } from "./runtime-source-busy.mjs";
import { formatRunCandidates } from "./run-candidates.mjs";
import { idBeginning, shortForm } from "./short-id.mjs";

const REPAIR_INTENT_INSPECT = "agent_runtime.repair_intent.inspect.v1";

/** Read the exact source of a pending switch or a parked repair. */
export async function inspectRuntimeIntent({ agentId, target, stage, backend, requestBackend }) {
  let response;
  try {
    response = await requestBackend(backend.profile, {
      operation: REPAIR_INTENT_INSPECT, requiredCapabilities: [REPAIR_INTENT_INSPECT],
      body: { schemaVersion: 1, agentId, ...target },
    }, backend.transportOptions);
  } catch (error) {
    return { error: backendRequestFailure(error, backend.profile) };
  }
  const intent = parseAgentRuntimeIntent(response?.result, { agentId, stage, ...target });
  return intent ? { intent } : { error: { code: "agent_runtime_repair_intent_invalid",
    message: `The backend did not describe the ${stage === "admitted" ? "pending" : "failed"} change. Inspect it with dure runtime get ${agentId}; nothing was started.` } };
}

const HOLD_READ_MS = 10 * 60_000;

/** Reads what holds the change that waits for an Agent's rest, each time
 * `everyMs` passed since that was last heard: the turn it waited for may have
 * ended and left work running (#2961). A read, which can't apply the change.
 * Resolves to the busy reason, the work behind it and the processes a restart
 * over that work would stop, or to nothing, also where a backend can't be
 * asked. A reader for every look (`everyMs` 0) gets the `error` of a backend that has no such read. */
export const runtimeHoldReader = ({ agentId, requestBackend, now, heardAt, everyMs = HOLD_READ_MS }) => async (backend) => {
  if (now() - heardAt < everyMs) return undefined;
  heardAt = now();
  try {
    // Short: Ctrl-C and the end of the wait come after it.
    const { result } = await requestBackend({ ...backend.profile, deadlineMs: 10_000 }, { operation: "agent_runtime.at_rest.inspect",
      requiredCapabilities: [AGENT_RUNTIME_AT_REST_CAPABILITY], body: { schemaVersion: 1, agentId } }, backend.transportOptions);
    if (typeof result?.reasonCode !== "string") return undefined;
    return { reasonCode: result.reasonCode, backgroundWork: normalizeBackgroundWork(result.backgroundWork),
      ...parseBackgroundProcesses(result) };
  } catch (error) {
    // Only a caller that acts on each read needs to hear that there is none.
    const failure = backendRequestFailure(error, backend.profile);
    return everyMs === 0 && failure.remoteCode === "backend_operation_unsupported" ? { error: failure } : undefined;
  }
};

export const RUNTIME_HELP = `Usage:
  dure runtime idle [--backend ID] [--json]
  dure runtime idle set <milliseconds> --expected-revision N [--backend ID] [--json]
  dure runtime idle disable --expected-revision N [--backend ID] [--json]
  dure runtime get <agent-id> [--backend ID] [--json]
  dure runtime switch <agent-id> chat|terminal [--backend ID] [--json]
    [--idempotency-key KEY] [--deadline-ms MS] [--expected-revision N]
    [--expected-operation-id ID] [--only-if-ended] [--share-conversations]
    [--model MODEL [--effort EFFORT]]
    [--account ACCOUNT_ID|default [--credential-generation ID] [--provider PROVIDER]]
  dure runtime hibernate <agent-id> --expected-revision N [--wake-after-stop] [--backend ID] [--json]
  dure runtime wake <agent-id> --operation-id ID --expected-revision N
    [--conversation-id ID] [--backend ID] [--json] [--idempotency-key KEY] [--deadline-ms MS]

Uses the backend directly; no open Dure window is required.
get also takes the first 6 or more characters of an Agent ID; the others take whole IDs.
Idle shows retained observations for a bounded page, not a complete session census.
Journal outcomes cover hibernations among the latest 64 runtime transition admissions.
Confirmed source stops do not measure reclaimed memory or every auxiliary process.
An agent rests after one day of confirmed idle, in a terminal or as a Chat, and a
message, a click or typing in the app wakes it with its conversation. Cursor
terminals, which no message can wake, stay awake. Agents started by a schedule
rest after 30 minutes; this setting can shorten that, but idle disable does not cover
them. To keep one agent awake, use dure runs keep-awake.
Idle set persists a backend policy across restarts
(1000..2592000000 milliseconds); idle disable persists an opt-out.
Use idle to read the policy revision before configuring. Host-measured idle time
survives policy changes; enabling can admit an already-idle source after fresh checks.
DURE_SESSION_IDLE_AFTER_MS seeds only a missing policy; saved settings take precedence.
Switch preserves the conversation and selected credential. A busy source is
retained; a running turn or unsent input is never discarded. Background work a
session started (shells, subagents, workflows) is lost to its restarted provider
process, though a script may run on by itself; let it finish first. Failed stopped targets are
replaced through the same backend transition as the app.
Switch and wake retain the original project and working folder. --project,
--path and --cwd are refused before backend access. Use dure runs move AGENT
--project PROJECT --json to preview an idle or stopped Claude or Codex
conversation on the same backend. Claude Terminal moves require CLI 2.1.223 or later and exact history.
Original checkout ownership is retained. Keep the exact Apply command for retries;
Chat and Terminal moves preserve their mode; unobservable sources remain unsupported.
Switch --expected-revision fences the observed source without changing its
account. With --expected-operation-id, it replaces only that exact failed
operation and requires --expected-revision. Project-move repair commands retain
both values to resume in the source folder, including after response loss.
If an older backend refuses this fence, update that backend; do not drop the flag.
With --only-if-ended, a source that still runs is refused and left running, also
when it is idle.
--share-conversations agrees that an Antigravity account shares its conversations
with the others, which the first switch that keeps one needs. Without it such a
switch is refused before anything stops; runs switch-account previews what changes.
It is for a person to give: inside an agent's session it is refused.
--model goes on with that model in the same conversation and permission mode.
Without --effort the agent runs at the model's default effort. An agent stopped at the
limit of one group of models can go on with a model of another group this way, on
the same login: switch it, then dure send it a message. dure inspect names the group.
An explicit --account changes credentials through that same transition. A named
account requires its exact --credential-generation; default requires none.
Both account selections require --expected-revision. A local Terminal switch
whose provider exits as it starts is saved but not running; it reports
agent_runtime_target_exited with the dure runs resume command that restarts it.
--provider moves an agent to another provider, on the account --account names there:
between Claude Code and Codex, a Chat to a Chat and a terminal to a terminal. It stays the
same agent and goes on in a new conversation, told what was done so far. A terminal
with unsent text, or whose conversation Dure can't read, is refused and keeps running.
Its permission mode stays, or the nearest stricter one that provider has; the
model and effort are that provider's own. Only work on a personal login moves,
whoever asks: work never goes from a company login to a personal one or to
another company, and providers name a company differently, so Dure can't tell
that two of them are the same company.
Use dure runs switch-account <name-or-id> --account ACCOUNT to preview a
same-conversation switch and obtain the revision-fenced command, including for
an Agent without a Run record. recovery get PROVIDER lists registered accounts
with names and usage; --json adds IDs/generations. Claude and Codex use the same path.
Hibernate stops only a quiescent, resumable runtime; wake retains its conversation.
A runtime with no provider conversation, such as a Run whose first turn never
started, cannot hibernate; retire it with dure remove AGENT --yes instead.
Hibernate --wake-after-stop starts the same conversation again once its stop is
recorded, on the Host the backend starts now, such as after an update. A
terminal session whose only pending work is scheduled prompts (cron jobs) is
taken too; its new session is told which carried over and how long the restart took.
Wake --conversation-id checks the saved conversation before launch; it never selects another.
Use get to obtain the selection revision for hibernate, or the operation ID and
journal revision for wake. These commands do not enable automatic cleanup.
After response loss, inspect with get before taking another action. Reusing
--idempotency-key replays the original request, not a new replacement.`;

/** The backend refuses a switch whose source still runs when asked to. */
const ONLY_IF_ENDED_CAPABILITY = "agent_runtime.transition.only_if_ended.v1";
/** The backend moves an agent to another provider (#2857). */
const PROVIDER_MOVE_CAPABILITY = "agent_runtime.transition.provider_move.v1";
/** And one in a Chat to Claude's. */
const MOVE_TO_CLAUDE_CAPABILITY = "agent_runtime.transition.provider_move.to_claude.v1";
/** And one in a terminal to the other provider's terminal. */
const TERMINAL_PROVIDER_MOVE_CAPABILITY = "agent_runtime.transition.provider_move.terminal.v1";
/** And back to Claude's terminal. */
const TERMINAL_MOVE_TO_CLAUDE_CAPABILITY = "agent_runtime.transition.provider_move.terminal.to_claude.v1";
/** The backend keeps the login an agent still runs on, ending a switch to
 * another that waits (#3836). */
export const KEEP_CURRENT_LOGIN_CAPABILITY = "agent_runtime.transition.keep_current_login.v1";
/** The backend starts a hibernated runtime again once its stop is recorded. */
const WAKE_AFTER_STOP_CAPABILITY = "agent_runtime.hibernate.wake_after_stop.v1";
/** That restart may end background work its turn left running, and still
 * refuses a running turn, an open question or unsent text (#3716). */
export const STOP_BACKGROUND_WORK_CAPABILITY = "agent_runtime.hibernate.wake_after_stop.stop_background.v1";
/** Backends that wake a resting terminal agent for a message (#3928). */
export const WAKE_MESSAGE_CAPABILITY = "agent_runtime.wake.message.v1";

/** Whether a hibernate may ask the backend to start the runtime again after
 * its stop: the profile declares it, so the request may require it, and the
 * backend that answered has it. */
export const restartsAfterStop = (profile, observed) =>
  [profile?.expected?.capabilities, observed?.capabilities]
    .every((capabilities) => Array.isArray(capabilities) && capabilities.includes(WAKE_AFTER_STOP_CAPABILITY));

const PROFILES = { chat: "structured_protocol", terminal: "native_cli" };

/** Hibernate wakes only the conversation it retained. The backend refuses a
 * source with none before stopping anything; older backends sent the same
 * refusal as an invalid journal record. This CLI owns the guidance, and names
 * the stop that retires the runtime without resuming it. */
const UNRESUMABLE_HIBERNATE = {
  agent_runtime_provider_conversation_unavailable:
    "This runtime has no provider conversation to resume, for example a Run whose first turn never started.",
  agent_runtime_transition_request_invalid:
    "The backend refused to record this hibernation. Older backends refuse a runtime with no provider conversation to resume this way, for example a Run whose first turn never started.",
};

/** A restart that wakes after its stop starts a terminal runtime never given
 * a message fresh. The backend refuses one with no conversation it knows that
 * something was said to, such as one that ran a turn its Host named no
 * conversation for; backends before that refuse a runtime never given a
 * message the same way. Both refusals come before anything is stopped. */
const UNCLEAR_RESTART = {
  agent_runtime_provider_conversation_unavailable:
    "Dure knows no conversation to restart this runtime in, and a fresh start could lose what was said there. Older backends also refuse a runtime never given a message this way.",
  agent_runtime_transition_request_invalid:
    "The backend refused to record this restart. Older backends refuse a runtime with no provider conversation this way, for example a Run whose first turn never started.",
};

/** Whether a restart that wakes after its stop was refused for a reason
 * `UNCLEAR_RESTART` names, before anything was stopped. */
export function restartRefusedBeforeStop(error) {
  return Object.hasOwn(UNCLEAR_RESTART, error?.remoteCode ?? error?.code ?? "");
}

function withHibernateGuidance(error, { agentId, backendProfileId, wakeAfterStop }) {
  const code = error?.remoteCode ?? error?.code;
  if (wakeAfterStop) {
    const reason = UNCLEAR_RESTART[code];
    return reason ? { ...error, message: `${reason} Nothing was stopped.` } : error;
  }
  const reason = UNRESUMABLE_HIBERNATE[code];
  if (!reason) return error;
  const backend = backendProfileId ? ` with DURE_BACKEND_PROFILE=${backendProfileId}` : "";
  return {
    ...error,
    message: [
      reason,
      "Hibernate keeps only a resumable conversation, so nothing was stopped.",
      `To retire this runtime without resuming it, run dure remove ${agentId} --yes${backend}.`,
    ].join(" "),
  };
}

/** A command is an intent plus a formatter. The service owns admission,
 * replacement, and replay; local and SSH use the same transport contract.
 * `observeNativeTarget(receipt)` answers whether the local Hmux shows a
 * switched Terminal target as already exited. */
export async function collectAgentRuntimeCommand({
  args,
  resolveBackend,
  requestId = randomUUID(),
  deadlineMs: ownDeadlineMs,
  expectedRevision,
  expectedOperationId,
  expectedJournalRevision,
  operationId,
  conversationId,
  account,
  // Another provider the agent goes on with, on `account`.
  provider,
  shareConversations = false,
  // Whether the caller asked `refuseSharingByAgent` already.
  agreementChecked = false, environment, loadRegistry,
  // The app's Agent list with how much of it was read (loadSessionClientProjection).
  loadAgentList,
  credentialGeneration,
  // The model, effort and permission mode a switch starts the agent with; without it they stay.
  launchSelection,
  // Or a person's --model, with --effort or that model's default one.
  model, effort,
  onlyIfEnded = false,
  // A switch its backend keeps for the Agent's rest instead of refusing it
  // while the Agent is busy (#3902): how long it may wait (`withinMs`), and
  // the waiting change it was built on, which it replaces (`replaces`). The
  // report of one that waits has `waits` (the change and the busy reason)
  // and no `result`.
  atRest,
  wakeAfterStop = false,
  stopBackgroundWork = false,
  // The processes the person agreed to lose by that restart (#4681).
  stopProcesses,
  // What a sender wakes a resting terminal agent for (wakeAgentRuntime).
  message,
  requestBackend = performBackendProfileRequest,
  observeNativeTarget,
}) {
  const [action, , target] = args;
  // get may take the beginning of an Agent ID, made whole below.
  let agentId = args[1];
  const idle = action === "idle";
  const changesLaunch = hasLaunchSelection({ model, effort });
  const idleConfigure = idle && args.length > 1;
  const idleBody = idleConfigure
    ? agentRuntimeIdleConfigureBody({ command: agentId, afterMs: target, expectedRevision })
    : undefined;
  const base = { schemaVersion: 1, action, ...(idle ? {} : { agentId }), requestId };
  const failure = (error) => ({ ...base, ok: false, error });
  const lifecycle = action === "hibernate" || action === "wake";
  const deadlineMs = ownDeadlineMs ??
    (lifecycle || action === "switch" ? BACKEND_WORKFLOW_DEADLINE_MS : 45_000);
  const accountSwitch = action === "switch" && account !== undefined;
  const stay = expectedJournalRevision !== undefined;
  const targetExecutionProfile = accountSwitch ? agentExecutionProfile(account, credentialGeneration) : undefined;
  const lifecycleBody = action === "hibernate"
    ? agentRuntimeHibernateBody({ agentId, expectedSourceRevision: expectedRevision, wakeAfterStop, stopBackgroundWork, stopProcesses })
    : action === "wake"
      ? agentRuntimeWakeBody({ agentId, operationId, expectedJournalRevision: expectedRevision,
          expectedProviderConversationRef: conversationId, message })
      : undefined;
  if (
    (!idle && !agentId) ||
    !(
      (idle && args.length === 1) ||
      (idleConfigure && idleBody && args.length === (agentId === "set" ? 3 : 2)) ||
      (action === "get" && args.length === 2) ||
      (action === "switch" &&
        args.length === 3 &&
        Object.hasOwn(PROFILES, target)) ||
      (lifecycle && args.length === 2 && lifecycleBody &&
        (action !== "hibernate" || operationId === undefined))
    ) ||
    (!lifecycle && (operationId !== undefined || (!idleConfigure && action !== "switch" && expectedRevision !== undefined))) ||
    (action === "switch" && expectedRevision !== undefined &&
      (!Number.isSafeInteger(expectedRevision) || expectedRevision < 1)) ||
    (expectedOperationId !== undefined &&
      (action !== "switch" || !isDureDomainIdV1(expectedOperationId) ||
        !Number.isSafeInteger(expectedRevision) || expectedRevision < 1)) ||
    (stay && (!accountSwitch || !expectedOperationId || !Number.isSafeInteger(expectedJournalRevision) ||
      expectedJournalRevision < 1 || onlyIfEnded || shareConversations || provider !== undefined)) ||
    (account !== undefined && !accountSwitch) ||
    (provider !== undefined && (!accountSwitch || !isDureDomainIdV1(provider))) ||
    (onlyIfEnded && action !== "switch") ||
    (changesLaunch && (action !== "switch" || provider !== undefined || launchSelection !== undefined || model === undefined ||
      invalidLaunchSelection({ model, effort }))) ||
    (atRest !== undefined && (action !== "switch" || onlyIfEnded || stay || expectedRevision === undefined)) ||
    ((wakeAfterStop || stopBackgroundWork || stopProcesses) && action !== "hibernate") ||
    (accountSwitch && (!isDureDomainIdV1(account) || !Number.isSafeInteger(expectedRevision) || expectedRevision < 1 ||
      (account === "default" ? credentialGeneration !== undefined : !isDureDomainIdV1(credentialGeneration)))) ||
    (shareConversations && action !== "switch") ||
    (!accountSwitch && credentialGeneration !== undefined) ||
    (action !== "wake" && conversationId !== undefined) ||
    !Number.isSafeInteger(deadlineMs) ||
    deadlineMs < 1
  ) {
    return failure({ code: "runtime_command_invalid", message: RUNTIME_HELP });
  }
  const byAgent = shareConversations && !agreementChecked
    ? await refuseSharingByAgent({ environment, loadRegistry }) : null;
  if (byAgent) return failure(byAgent);
  const backend = await resolveBackend();
  if (!backend?.profile || backend.error) {
    return failure(backendRequestFailure(backend?.error, backend?.profile));
  }
  if (isDureBackendProfileIdV1(backend.profile.id)) base.backendProfileId = backend.profile.id;
  const selectsHolder = ({ agentId: holderId, name }) => {
    // An exact ID of an unlisted Run takes precedence over this name.
    if (idBeginning(name)) return false;
    const registry = loadAgentList?.();
    if (registry?.state !== "available") return false;
    const matches = matchingAgents(registry, name);
    return matches.length === 1 && matches[0].id === holderId && agentMayRunOn(matches[0], backend);
  };
  if (action === "get" && shortForm(agentId)) {
    const whole = await wholeRuntimeAgentId({ selector: agentId, registry: loadAgentList?.(), backend, requestBackend,
      retry: (id) => ["runtime", "get", id, ...(base.backendProfileId ? ["--backend", base.backendProfileId] : [])] });
    if (whole.error) return failure(whole.error);
    agentId = whole.agentId;
    base.agentId = agentId;
  }
  const operation =
    idle ? `agent_runtime.idle.${idleConfigure ? "configure" : "inspect"}` : action === "get" ? "agent_runtime.projection.inspect" :
      action === "switch" ? "agent_runtime.transition" : `agent_runtime.${action}`;
  try {
    const response = await requestBackend(
      { ...backend.profile, deadlineMs },
      {
        requestId,
        operation,
        requiredCapabilities: [operation, ...(onlyIfEnded ? [ONLY_IF_ENDED_CAPABILITY] : []),
          ...(provider === undefined ? [] :
            [target !== "terminal" ? provider === "claude" ? MOVE_TO_CLAUDE_CAPABILITY : PROVIDER_MOVE_CAPABILITY
              : provider === "claude" ? TERMINAL_MOVE_TO_CLAUDE_CAPABILITY : TERMINAL_PROVIDER_MOVE_CAPABILITY]),
          ...(stay ? [KEEP_CURRENT_LOGIN_CAPABILITY] : []),
          ...(atRest ? [AGENT_RUNTIME_AT_REST_CAPABILITY] : []),
          ...(wakeAfterStop ? [WAKE_AFTER_STOP_CAPABILITY] : []),
          ...(stopBackgroundWork ? [STOP_BACKGROUND_WORK_CAPABILITY] : []),
          ...(message === undefined ? [] : [WAKE_MESSAGE_CAPABILITY])],
        body: action === "switch"
          ? agentRuntimeTransitionBody({
              agentId,
              targetInteractionProfile: PROFILES[target],
              expectedSourceRevision: expectedRevision,
              expectedOperationId,
              expectedJournalRevision,
              onlyIfEnded,
              shareConversations,
              ...(accountSwitch ? { targetExecutionProfile } : {}),
              // Only what was named, so a replay sends the same request: the
              // backend keeps the permission mode and resets the effort.
              targetLaunchSelection: changesLaunch ? { model, effort: effort ?? null } : launchSelection,
              ...(provider === undefined ? {} : { targetProviderId: provider }),
              atRest,
            })
          : idleBody ?? lifecycleBody ?? (idle ? { schemaVersion: 1 } : { schemaVersion: 1, agentId }),
      },
      { ...backend.transportOptions, deadlineMs },
    );
    const waits = atRest ? parseAgentRuntimeWaitingEnvelope(response.result) : undefined;
    if (waits) {
      const backgroundWork = normalizeBackgroundWork(response.result.backgroundWork);
      return { ...base, ok: true, backend: response.backend, waits: { ...waits, ...(backgroundWork ? { backgroundWork } : {}) } };
    }
    const result = idle ? parseAgentRuntimeIdleInspection(response.result) : action !== "switch"
      ? parseAgentRuntimeInspectionEnvelope(response.result, agentId)
      : parseAgentRuntimeTransitionEnvelope(response.result, agentId);
    if (!result || (stay && result.receipt.selectionRevision !== expectedRevision) ||
      (!stay && expectedOperationId !== undefined && (
        result.receipt.transitionLineage?.predecessorOperationId !== expectedOperationId ||
        result.receipt.authority?.interactionProfile !== PROFILES[target] ||
        result.receipt.selectionRevision !== expectedRevision + 1
      )) || (accountSwitch && (
        result.receipt.authority?.interactionProfile !== PROFILES[target] ||
        !sameAgentExecutionProfile(result.receipt.executionProfile, targetExecutionProfile) ||
        (provider !== undefined && result.receipt.providerId !== provider)
      )) || (idleConfigure && (result.policyRevision !== expectedRevision + 1 ||
        result.configuration !== (idleBody.policy.mode === "enabled" ? "enabled" : "disabled") ||
        result.afterMs !== (idleBody.policy.afterMs ?? null)))) {
      return failure({ code: "runtime_response_invalid" });
    }
    // The backend commits a Terminal target whose provider exited as it
    // started, so recovery can resume it. Nothing runs then; say so, with the
    // resume that restarts it, instead of reporting a running switch.
    if (observeNativeTarget && action === "switch" && PROFILES[target] === "native_cli" &&
        backend.profile.transport?.kind === "local" && await observeNativeTarget(result.receipt)) {
      const backendOption = base.backendProfileId ? ` --backend ${base.backendProfileId}` : "";
      return { ...base, ok: false, backend: response.backend, result, targetExited: true,
        error: { code: "agent_runtime_target_exited",
          message: "The switch was saved, but the provider exited as it started, so nothing is running. " +
            `Restart its conversation with: dure runs resume ${agentId} --confirm-restart${backendOption}` } };
    }
    const pending = result.pendingNativeRehost;
    if (action === "get" && pending?.state === "applying") {
      const source = agentRuntimeTerminalSession(result);
      const local = backend.profile.transport?.kind === "local";
      const finish = managedRehostFinishCommand({ agentId, operationId: pending.operationId,
        sourceSessionId: source.sessionId, sourceWorkspaceId: source.workspaceId,
        backendId: local ? backend.profile.id : undefined });
      return { ...base, ok: true, backend: response.backend, result,
        continuation: { finish, ...(!local && { onExecutionHost: true }) } };
    }
    const heldWake = agentRuntimeHeldWake(result, base.backendProfileId, selectsHolder);
    const continuedIn = result.state === "closed" && result.stage === "stopped" && result.continuedIn?.agentId !== agentId
      ? namedAgent(result.continuedIn) : undefined;
    return { ...base, ok: true, backend: response.backend, result, ...(heldWake && { heldWake }), ...(continuedIn && { continuedIn }) };
  } catch (error) {
    const failed = backendRequestFailure(error, backend.profile);
    const held = heldRefusal({ ...error?.details, agentId }, base.backendProfileId, selectsHolder);
    if (held && held.code === failed.remoteCode) return failure({ ...failed, message: held.message });
    // A switch kept for the account it goes to names that account (#2662).
    const refusal = (accountSwitch ? withSwitchTargetGuidance(failed, account) : undefined) ??
      withSourceBusyGuidance(failed, undefined, undefined, "retry",
        action === "hibernate" ? "Nothing was stopped." : undefined);
    // A restart after the stop that the backend refused leaves the agent asleep.
    if (action === "hibernate" && (refusal.remoteCode ?? refusal.code) === "agent_runtime_target_deferred") {
      const asleep = await collectAgentRuntimeCommand({ args: ["get", agentId],
        resolveBackend: async () => backend, requestBackend });
      const wakeTarget = asleep.ok ? agentRuntimeWakeTarget(asleep.result) : undefined;
      const backendOption = base.backendProfileId ? ` --backend ${base.backendProfileId}` : "";
      return failure({ ...refusal, message: "The agent stopped, but the backend refused to start it again, " +
        "so it sleeps until it is woken." + (wakeTarget
        ? ` Wake it with: ${dureCommandLine(runtimeWakeArgs(agentId, wakeTarget))}${backendOption}` : "") });
    }
    // A switch or a restart whose target did not start parks it; the runtime
    // says why.
    if ((action === "switch" || action === "hibernate") &&
      refusal.remoteCode === "agent_runtime_repair_required") {
      const parked = await collectAgentRuntimeCommand({ args: ["get", agentId],
        resolveBackend: async () => backend, requestBackend });
      const targetFailure = parked.ok ? agentRuntimeTargetFailure(parked.result) : undefined;
      // Only this change's own target: another may have parked since.
      const targetCheck = parked.ok && (!accountSwitch || parked.result.targetExecutionProfile?.reference_id === account)
        ? agentRuntimeTargetCheck(parked.result) : undefined;
      return failure({ ...refusal, ...(targetFailure && { targetFailure }), ...(targetCheck && { targetCheck,
        targetFix: parkedCheckWords(targetCheck, accountSwitch ? account : undefined) }) });
    }
    if (action === "hibernate") {
      return failure(withHibernateGuidance(refusal, { agentId, backendProfileId: base.backendProfileId, wakeAfterStop }));
    }
    // A switch the backend already admitted names the check its new login
    // waits on: it is under way and finishes by itself, so sending it again
    // isn't needed (#2662).
    const pending = action === "switch" && ownLoginPending(refusal);
    if (pending) return failure({ ...refusal, message: `The switch is under way. It finishes once ${pending}` });
    return failure(refusal);
  }
}

/** The backend's codes for a stop of the old session that failed, whose
 * provider may then still run: Hmux's, a managed provider's and Claude's. */
const OLD_SESSION_STOP_FAILED = new Set(["agent_runtime_stop_failed", "managed_provider_stop_failed",
  "claude_conversation_stop_failed"]);

/** What a `change` the backend still drives after `error` says. Only a stop
 * that failed can need the person to end the old provider, so only then do
 * the words name how to find it. */
export const keepsTryingMessage = (change, error) => `The ${change} is under way, and Dure keeps trying on its own.` +
  (OLD_SESSION_STOP_FAILED.has(error?.remoteCode) ? " If it stays that way, the old session's provider may still " +
    `run: dure ls shows its PID, and the ${change} goes on once that process has ended.` : "");

/** What a `change` (a switch, a move, a restart) the backend still drives
 * after `error` says, as the app says it (#2662); undefined otherwise. Hmux
 * couldn't confirm in time that the old session stopped: the change waits for
 * that stop. Else, when the read after the error found it `under_way` for no
 * login of its own, Dure's own next try. */
export const underWayMessage = (error, change, outcome) => error?.remoteCode === "agent_runtime_stop_outcome_unknown"
  ? `Hmux could not confirm that the old session stopped, so the ${change} waits for it. Dure keeps trying on its own ` +
    `and finishes the ${change} once that session has stopped.`
  : outcome === "under_way" && !ownLoginFailure(error?.remoteCode) ? keepsTryingMessage(change, error) : undefined;

/** What `agentId`'s runtime says about a change the backend refused with an
 * answer that leaves open whether it admitted the change, read and
 * classified by agentRuntimeChangeOutcome, with the runtime it read. Only a
 * backend's own answer is read after: a request lost on the way may still
 * run. Never sends the change again (#2662, #2877). The backend works on one
 * change of an agent at a time, so a read that waited for its turn until its
 * deadline is asked again, up to three times in all (#3702). */
export async function readAgentRuntimeChangeOutcome(failure, { agentId, backend, requestBackend, ...change }) {
  if (!failure?.remoteCode) return { outcome: "unknown" };
  let read;
  for (let reads = 0; reads < 3; reads += 1) {
    read = await collectAgentRuntimeCommand({ args: ["get", agentId],
      resolveBackend: async () => backend, requestBackend });
    if (read.error?.remoteCode !== "backend_request_deadline_exceeded") break;
  }
  return read.ok ? { outcome: agentRuntimeChangeOutcome(read.result, change), observed: read.result } : { outcome: "unknown" };
}

/** The `dure runtime wake` arguments that wake `agentId`'s dormant runtime
 * at its stop boundary, as agentRuntimeWakeTarget reads it. */
export const runtimeWakeArgs = (agentId, { operationId, expectedJournalRevision }) =>
  ["runtime", "wake", agentId, "--operation-id", operationId, "--expected-revision", String(expectedJournalRevision)];

/** Wakes `agentId`'s dormant runtime at its stop boundary through the
 * backend's runtime wake, by the workflow the app shares
 * (wakeManagedRuntime). Resolves to the stable runtime the backend resumed;
 * rejects with the backend's refusal, or with
 * ManagedRuntimeRecoveryIncompleteError when the runtime it answered with is
 * not stable. With `message`, the backend wakes a terminal agent for it:
 * `{ kind: "given", title, text }`, which it gives the agent, or
 * `{ kind: "follows" }`, which the sender opens in the Session it answers
 * with. An agent another message woke from the same stop is no refusal then. */
export function wakeAgentRuntime({
  agentId, operationId, expectedJournalRevision, message, requestId, backend, requestBackend,
}) {
  return wakeManagedRuntime({ state: "dormant" }, {
    wake: async () => {
      const report = await collectAgentRuntimeCommand({
        args: ["wake", agentId], operationId, expectedRevision: expectedJournalRevision, message, requestId,
        resolveBackend: async () => backend, requestBackend,
      });
      if (!report.ok) throw report.error;
      return report.result;
    },
  });
}

/** The whole ID of the one Agent on `backend` whose ID begins with
 * `selector`, as text shows it (#2924), among its Run records and the Agents
 * of the app's list it may run (wholeAgentId); a refusal names each that
 * fits, retried by its ID, since get takes no name. None that fits, a list
 * read in part, which may hold the one meant, or records that can't be read
 * select none. */
async function wholeRuntimeAgentId({ selector, registry, backend, requestBackend, retry }) {
  if (["partial", "invalid"].includes(registry?.state)) {
    return { error: { code: "agent_list_incomplete", message: `The app's Agent list couldn't be read in full, so ` +
      `${selector} may begin another Agent's ID. Use its exact Agent ID, as dure ls --json lists it.` } };
  }
  const here = registry?.state === "available"
    ? { ...registry, agents: registry.agents.filter((agent) => agentMayRunOn(agent, backend)) } : undefined;
  let whole;
  try {
    // Loaded here: Run selection reads runtimes through this command.
    const { wholeAgentId } = await import("./run-agent-selection.mjs");
    whole = await wholeAgentId({ selector, registry: here, backend, requestBackend, retry });
  } catch (error) {
    return { error: backendRequestFailure(error, backend.profile) };
  }
  if (whole.unread) return { error: whole.unread };
  if (whole.error) {
    return { error: { ...whole.error, candidates: whole.error.candidates?.map((candidate) =>
      ({ ...candidate, selector: undefined })) } };
  }
  if (whole.fitsNone) {
    return { error: { code: "run_not_found",
      message: `No Agent on backend ${backend.profile.id} has an ID that begins with ${selector}.` } };
  }
  // A selector the records hold whole, or by name, goes on as it was typed.
  return { agentId: whole.agentId ?? selector };
}

function registryAgentName(registry, agentId) {
  if (!agentId || !Array.isArray(registry?.agents)) return undefined;
  const match = registry.agents.find((agent) => agent.id === agentId);
  return match ? agentDisplayName(match) : undefined;
}

/** Older backends count nothing. */
function formatLastWeek(week) {
  const counts = [week?.rests, week?.wakes, week?.failedWakes];
  return counts.every((count) => Number.isSafeInteger(count) && count >= 0)
    ? [`Last 7 days: ${counts[0]} rested · ${counts[1]} woken · ${counts[2]} failed to wake`] : [];
}

export function nativeRehostLines(restart, continuation) {
  if (!restart) return [];
  if (restart.state !== "applying") {
    return ["Restart status unavailable. Dure could not read the Hmux journal."];
  }
  if (!continuation?.finish) return [];
  const label = continuation.onExecutionHost ? "Finish on the execution host" : "Finish";
  return [`${label}: ${dureCommandLine(continuation.finish)}`];
}

export function formatAgentRuntimeCommand(report, { registry } = {}) {
  const backendOption = report.backendProfileId ? ` --backend ${report.backendProfileId}` : "";
  const labelFor = (agentId, explicitName) =>
    explicitName || registryAgentName(registry, agentId) || agentId;
  if (!report.ok) {
    return [`${refusalLabel(report.error)}: ${report.error.message ?? "Runtime request failed"}`,
      ...formatRunCandidates(report.error.candidates, { short: true, besides: [report.agentId] }),
      ...(report.error.targetFailure ? [`Target failed: ${report.error.targetFailure}`] : []),
      ...(report.error.targetFix ? [report.error.targetFix] : []),
      ...(report.targetExited ? scheduledUntold(report.result.receipt) : []),
      `Request: ${report.requestId}`,
      // Inspect only by a whole ID: a beginning get refused would be refused
      // again, and candidates name the commands that read each.
      ...(report.error.candidates || (report.action !== "idle" && shortForm(report.agentId)) ? [] :
        [`Inspect: dure runtime ${report.action === "idle" ? "idle" : `get ${report.agentId}`}${backendOption}`])].join("\n");
  }
  if (report.action === "idle") {
    const status = report.result;
    return [
      `Automatic session hibernation: ${status.configuration}${status.afterMs === null ? "" : ` (after ${status.afterMs} ms)`}`,
      `Policy revision: ${status.policyRevision ?? "unavailable"}`,
      `Observed: ${status.observedAtMs === null ? "not yet sampled" : new Date(status.observedAtMs).toISOString()}`,
      `Scope: ${status.partial ? "partial page" : "last scan page"} (${status.agents.length} agents)`,
      ...(status.reasonCode ? [`Reason: ${status.reasonCode}`] : []),
      ...status.agents.map((agent) => `${labelFor(agent.agentId, agent.name)}: ${agent.state}${agent.reasonCode ? ` · ${agent.reasonCode}` : ""}${agent.observedIdleMs === null ? "" : ` · ${agent.observedIdleMs} ms observed idle`}`),
      ...formatLastWeek(status.lastWeek),
      ...formatReclamation(status.reclamation, labelFor),
      `Request: ${report.requestId}`,
    ].join("\n");
  }
  const profile = report.result.receipt?.authority?.interactionProfile;
  const wakeTarget = agentRuntimeWakeTarget(report.result);
  const restingSinceMs = agentRuntimeRestingSinceMs(report.result);
  const repair = agentRuntimeRepairTarget(report.result);
  const failure = agentRuntimeTargetFailure(report.result);
  const label = labelFor(report.agentId, report.agentName ?? report.result.projectionContext?.agent?.name);
  const restart = report.action === "get" ? report.result.pendingNativeRehost : undefined;
  const state = restart?.state === "applying" ? "applying" :
    restingSinceMs !== undefined ? "resting" : wakeTarget ? "dormant" : report.result.state ?? "stable";
  const lines = [
    `${label}: ${state}${profile ? ` (${profile})` : ""}`,
    ...nativeRehostLines(restart, report.continuation),
    ...(restingSinceMs === undefined ? [] : [`Resting since: ${new Date(restingSinceMs).toISOString()}`]),
    ...(report.result.stage ? [`Stage: ${report.result.stage}`] : []),
    ...(report.result.closedBy ? [`Closed by: ${report.result.closedBy}`] : []),
    ...(report.result.operationId
      ? [`Operation: ${report.result.operationId}`]
      : []),
    ...(report.result.receipt?.selectionRevision ? [`Selection revision: ${report.result.receipt.selectionRevision}`] : []),
    ...(report.result.journalRevision ? [`Journal revision: ${report.result.journalRevision}`] : []),
    ...(wakeTarget ? [`Wake: ${dureCommandLine(runtimeWakeArgs(report.agentId, wakeTarget))}${backendOption}`] : []),
    ...(report.heldWake ? [report.heldWake.message] : []),
    ...(report.continuedIn ? [continuedMessage(report.continuedIn), openHolder(report.continuedIn, { backendId: report.backendProfileId })] : []),
    ...(failure ? [`Target failed: ${failure}`] : []),
    ...(repair ? [`Recover: dure runs resume ${report.agentId}${backendOption}`] : []),
    ...(report.action === "switch" && profile === "structured_protocol" ? scheduledUntold(report.result.receipt) : []),
    `Request: ${report.requestId}`,
  ];
  return (label !== report.agentId ? withAgentId(lines, { agentId: report.agentId }) : lines).join("\n");
}

function formatReclamation(value, labelFor = (id) => id) {
  const evidence = parseRuntimeReclamation(value);
  if (!evidence || evidence.state !== "available") {
    return [`Source-stop outcomes: unavailable (${evidence?.reasonCode ?? "not supplied by producer"})`];
  }
  return [
    `Journal: ${evidence.entries.length} hibernation outcomes among ${evidence.scanned} latest runtime admissions${evidence.partial ? "; older admissions omitted" : ""}`,
    `Journal observed: ${new Date(evidence.observedAtMs).toISOString()}`,
    ...evidence.entries.map((entry) => `${entry.operationId}: source stop ${entry.stopState}; wake ${entry.wakeState} · ${labelFor(entry.agentId, entry.name)} · revision ${entry.journalRevision} · ${entry.stage}${entry.reasonCode ? ` · ${entry.reasonCode}` : ""}`),
    "Memory bytes and auxiliary-process release: unmeasured",
  ];
}
