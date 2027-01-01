import { shutdownRefusal } from "./contracts/provider-catalog.mjs";
import { managedRehostFinishCommand } from "./managed-rehost-identity.mjs";
import { randomUUID } from "node:crypto";
import { collectAgentRuntimeCommand, inspectRuntimeIntent, restartsAfterStop, runtimeWakeArgs } from "./agent-runtime-command.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, loadSessionClientProjection, matchingAgents } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { listedNow } from "./listed-agent-names.mjs";
import { PERMISSION_OVERRIDE_MODES } from "./contracts/permission-resolution.mjs";
import { checkedChoice } from "./run-agent-selection.mjs";
import { supersededRefusal } from "./run-reference.mjs";
import { withAgentId } from "./run-reference.mjs";
import { shortId } from "./short-id.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import {
  classifySourceSession, hostAbsentOperationId, readSourceSession, supportsHostAbsentStart,
} from "./managed-rehost-source-host.mjs";
import { collectManagedRehostStatus, observeManagedRehostSource } from "./managed-rehost-status.mjs";
import {
  agentConversationResumeArgs,
  agentRuntimeChatBinding,
  agentRuntimeHeldWake,
  agentRuntimeLaunchSource,
  agentRuntimeRepairTarget,
  agentRuntimeRestartableClosedSource,
  agentRuntimeSourceUnavailableReason,
  agentRuntimeRestingSinceMs,
  agentRuntimeWakeTarget,
} from "./contracts/agent-runtime.mjs";

const RUNTIME_TARGETS = { native_cli: "terminal", structured_protocol: "chat" };
const ACCOUNT_LIST_CAPABILITY = "account_recovery.v1";

/** Why a terminal Agent can't restart on its account: its backend no longer
 * lists it, as after the person forgot it (#3202). Hmux would restart the
 * provider, and the backend would then refuse to publish it. Undefined when
 * the account is listed, or the backend can't say. */
async function unregisteredAccount({ observation, backend, requestBackend = performBackendProfileRequest }) {
  const login = observation.receipt?.executionProfile;
  const providerId = observation.receipt?.providerId;
  if (login?.kind !== "credential_reference" || typeof providerId !== "string" ||
      !backend.profile.expected?.capabilities?.includes(ACCOUNT_LIST_CAPABILITY)) return undefined;
  let profiles;
  try {
    const { result } = await requestBackend(backend.profile, {
      operation: "provider_recovery.get", requiredCapabilities: [ACCOUNT_LIST_CAPABILITY],
      body: { schemaVersion: 1, providerId },
    }, backend.transportOptions);
    profiles = result?.profiles;
  } catch {
    return undefined;
  }
  if (!Array.isArray(profiles) || profiles.some((profile) => profile?.referenceId === login.reference_id)) {
    return undefined;
  }
  return { code: "provider_credential_profile_forgotten",
    message: `${providerId} account ${login.reference_id} is not registered on this backend, so this Agent ` +
      "can't restart on it. Nothing was restarted. Add the account again, or resume the Agent on another account." };
}

/** Replace one exact failed runtime change with its source. Naming no account
 * keeps the source's account, launch settings and folder; the backend resumes
 * the same conversation through the app's repair. */
export const runtimeRepairCommand = ({ agentId, interactionProfile, sourceRevision, operationId, idempotencyKey, backendId }) => [
  "runtime", "switch", agentId, RUNTIME_TARGETS[interactionProfile], "--expected-revision", String(sourceRevision),
  "--expected-operation-id", operationId, "--idempotency-key", idempotencyKey, "--backend", backendId, "--json"];

/** Name candidates carry exact selectors: project/name when that is unique,
 * and the Agent ID, which runs resume accepts with or without a Run record. */
function nameCandidates(agents, name) {
  return agents.map((agent) => {
    const display = agentDisplayName(agent);
    const qualified = typeof agent.project === "string" && display ? `${agent.project}/${display}` : undefined;
    const unique = qualified && agents.filter((other) =>
      other.project === agent.project && agentDisplayName(other) === display).length === 1;
    return { agentId: agent.id, name: display ?? name, project: agent.project ?? null,
      providerId: agent.provider ?? null, sessionId: agent.sessionId ?? null,
      retry: unique && qualified !== name ? ["hmux", "rehost", "--name", qualified] : ["runs", "resume", agent.id] };
  });
}

/** Initial same-launch requests share recovery planning; advanced modes retain their owner. */
export function isManagedRehostNameRequest(opts) {
  return Boolean(opts.name || opts.rest[1]) && opts.rest.length <= (opts.name ? 1 : 2) &&
    !opts.fresh &&
    ["operationId", "permissionMode", "conversationId", "existingSessionId", "targetPanelId",
      "fromSession", "workspace", "credentialReference", "credentialGeneration", "provider",
      "cwd", "agentName", "spaceId", "desktopId", "windowLabel", "to"].every(
      (key) => opts[key] === undefined,
    );
}

/**
 * The rehost Hmux already holds for this exact source. Hmux refuses a second
 * operation for a source, and the Agent's binding names that source until the
 * held operation is published, so recovery continues it instead of proposing
 * another. Undefined when Hmux holds none or gave no exact answer; its own
 * admission fence still refuses a second operation then.
 */
async function heldManagedRehost({ sessionId, workspaceId, command, run }) {
  const held = await observeManagedRehostSource({ sessionId, workspaceId, command, run });
  if (!held || held.state === "not_found") return undefined;
  const unconfirmed = { unconfirmed: held.state === "resolved" ? held.operationIds : [held.operationId] };
  // A completed edge from this source that its binding never named.
  if (held.state === "resolved") {
    return held.operationIds.length === 1 ? { operationId: held.operationIds[0], nativeState: "completed" } : unconfirmed;
  }
  // Latest-successor resolution stops at the first pending edge, which may
  // belong to a later generation. Continue only this source's own operation.
  try {
    const exact = await collectManagedRehostStatus({ sessionId, workspaceId, operationId: held.operationId, command, run });
    if (exact.ok && exact.result.state !== "not_found") {
      return { operationId: held.operationId, nativeState: exact.result.state === "resolved" ? "completed" : "running" };
    }
  } catch {
    /* Refuse below: an unconfirmed operation is never replaced. */
  }
  return unconfirmed;
}

/**
 * What Hmux observes of the selected source's exact generation: `absent` when
 * its Host no longer answers, `exited`, `missing` when Hmux has no record of
 * it, `running`, or `unobserved`. An absent or missing one carries the
 * conversation to continue, null when none is known. For the others the
 * native rehost asks the Host itself.
 */
async function observeSourceHost({ source, sessionId, workspaceId, conversationId, command, run }) {
  const session = await readSourceSession({ command, run, sessionId, workspaceId });
  if (session === null) return { state: "missing", conversationId };
  if (!session) return { state: "unobserved" };
  const decision = classifySourceSession(session, { source, conversationId }, { includeExited: true });
  if (decision.outcome === "running") return { state: "running" };
  if (decision.outcome !== "restore" && decision.reason !== "no_conversation_id") return { state: "unobserved" };
  return session.health === "exited" ? { state: "exited" }
    : { state: "absent", conversationId: decision.conversationId ?? null };
}

/** Why a restart that must not end a running session is not admitted. */
function notEnded(state, agentId) {
  return state === "running"
    ? { code: "rehost_source_running", message: `${agentId} still runs, so nothing was stopped or started.` }
    : { code: "rehost_source_unobserved", message: `Hmux can't show whether ${agentId}'s session has ended, so nothing was ` +
      "stopped or started." };
}

/** Why a recovery is refused for an Agent whose runtime, as `observation`
 * shows it, offers no source to restart, such as a runtime change under way. */
export const nativeSourceUnavailable = (observation) => agentRuntimeHeldWake(observation) ?? {
  code: "rehost_native_source_unavailable",
  message: `This observation does not provide a native source. ${agentRuntimeSourceUnavailableReason(observation)}`,
};

/** What restarts an Agent in the permission mode `permissionOverride` names,
 * from the `launchSelection` it had; undefined where that is its mode. The
 * command is its own retry: once the Agent runs in the mode, it does nothing. */
function permissionTarget({ agentId, permissionOverride, launchSelection, backendId }) {
  const permissionMode = PERMISSION_OVERRIDE_MODES[permissionOverride];
  if (launchSelection?.permissionMode === permissionMode) return undefined;
  const start = ["runs", "resume", agentId, "--permission-override", permissionOverride,
    "--confirm-restart", "--backend", backendId, "--json"];
  return { permissionOverride, start, retry: [...start],
    launchSelection: { ...launchSelection, permissionMode } };
}

/** The restart of the Agent `observation` shows in another permission mode,
 * which keeps its login, model, effort and conversation. Undefined where a plain
 * resume is that restart: the Agent has the mode already, or its unfinished
 * change is repaired. */
function permissionRestart({ agentId, observation, permissionOverride, backendId }) {
  if (agentRuntimeRepairTarget(observation)) return undefined;
  const source = agentRuntimeLaunchSource(observation);
  if (!source) {
    const resting = agentRuntimeWakeTarget(observation);
    return { ok: false, error: { code: "rehost_native_source_unavailable",
      message: "Only an Agent that runs or was stopped can restart with another permission mode. Nothing was restarted. " +
        (resting ? `This one rests. Wake it with ${dureCommandLine(["runs", "resume", agentId, "--confirm-restart", "--backend", backendId])}, then run this command again.`
          : agentRuntimeSourceUnavailableReason(observation)) } };
  }
  const target = permissionTarget({ agentId, permissionOverride, launchSelection: source.launchSelection, backendId });
  if (!target) return undefined;
  return { ok: true, state: "preview", backendExecution: "not_requested",
    continuation: {
      kind: "runtime_permission", ...target, targetInteractionProfile: source.interactionProfile,
      expectedSourceRevision: source.selectionRevision, requestId: randomUUID(),
      status: ["runtime", "get", agentId, "--backend", backendId, "--json"],
    } };
}

/** The client owns the name; the backend supplies the source. This does not admit an operation.
 * With `onlyIfEnded` a native source that is not shown to have ended is refused.
 * `conversationId` is the conversation the caller continues: an ended source's
 * restart is fenced to it, also when nobody recorded one. `runtime` is the
 * runtime get report of the Agent (collectAgentRuntimeCommand's, with the
 * answering backend) that the caller just read on the same backend, which
 * this then does not read again. `permissionOverride` is the permission mode the
 * Agent runs in afterwards. */
export async function collectManagedRehostPreview({
  opts, registry, agentId: durableAgentId, resolveBackend, requestBackend, command, run, onlyIfEnded = false, conversationId,
  runtime, permissionOverride,
}) {
  const name = (opts.name || opts.rest[1]).trim();
  const base = { schemaVersion: 1, name, nativeExecution: "not_requested" };
  const failure = (error, details = {}) => ({ ...base, ok: false, error, ...details });
  if (durableAgentId === undefined && registry.state !== "available") {
    return failure({ code: "rehost_name_projection_unavailable",
      message: "The complete client name projection is unavailable. Inspect an exact Agent with dure runtime get <agent-id>." });
  }
  let resolvedBackend;
  const getBackend = () => (resolvedBackend ??= Promise.resolve().then(() => resolveBackend()));
  const now = durableAgentId === undefined
    ? await listedNow({ registry, selector: name, backendOf: getBackend, requestBackend })
    : registry;
  const matches = durableAgentId === undefined ? matchingAgents(now, name) : [{ id: durableAgentId }];
  if (matches.length === 0) {
    return failure({ code: "rehost_name_not_found",
      message: `No Agent named ${name} is in the app's name projection. A closed or dispatched Agent can leave it; ` +
        "find it with dure runs list or dure ls and preview recovery with dure runs resume <name>." });
  }
  if (matches.length !== 1 || !isDureDomainIdV1(matches[0]?.id)) {
    return failure({ code: "rehost_name_not_unique", candidates: nameCandidates(matches, name),
      message: `${matches.length} Agents match ${name}. Retry with one exact selector:` });
  }
  const backend = await getBackend();
  if (!backend?.profile || backend.error) {
    return failure(backendRequestFailure(backend?.error, backend?.profile), { agentId: matches[0].id });
  }
  const choice = durableAgentId !== undefined ? { agent: matches[0] } : await checkedChoice({ selector: name, agent: matches[0],
    registry: now, backend, resolveBackend: async () => backend, requestBackend,
    retry: (id) => ["hmux", "rehost", id, "--backend", backend.profile.id] });
  if (choice.error) return failure(choice.error);
  const agentId = choice.agent?.id ?? name;
  if (choice.agent?.name) base.agentName = agentDisplayName(choice.agent);
  // Wake and restart are backend transitions, so they reach a remote backend
  // too; only a native rehost needs the execution host's own Hmux.
  const report = runtime ?? await collectAgentRuntimeCommand({
    args: ["get", agentId], resolveBackend: async () => backend, requestBackend,
  });
  if (!report.ok) return failure(report.error, { agentId });
  const observation = report.result;
  const superseded = supersededRefusal(observation);
  if (superseded) return { ...base, agentId, ...superseded };
  const ended = shutdownRefusal(observation.receipt?.providerId ?? observation.projectionContext?.agent?.providerId);
  if (ended) return failure(ended, { agentId, observation });
  if (report.heldWake) return failure(report.heldWake, { agentId, observation });
  const changed = permissionOverride === undefined ? undefined
    : permissionRestart({ agentId, observation, permissionOverride, backendId: backend.profile.id });
  if (changed) return { ...base, agentId, backend: report.backend, observation, ...changed };
  // A hibernated Agent, terminal or Chat, wakes where it stopped.
  const wake = agentRuntimeWakeTarget(observation);
  if (wake) {
    const requestId = randomUUID();
    const start = [...runtimeWakeArgs(agentId, wake),
      "--idempotency-key", requestId, "--backend", backend.profile.id, "--json"];
    return {
      ...base, ok: true, state: "preview", backendExecution: "not_requested",
      agentId, backend: report.backend, observation,
      continuation: {
        kind: "runtime_wake", ...wake, requestId, start, retry: [...start],
        status: ["runtime", "get", agentId, "--backend", backend.profile.id, "--json"],
      },
    };
  }
  const repair = agentRuntimeRepairTarget(observation);
  if (repair) {
    // A change whose target never started (an account switch whose provider
    // exited as it started) keeps no provider running. The app's repair
    // replaces that exact change with the stopped source.
    const { intent, error } = await inspectRuntimeIntent({ agentId, target: repair, stage: observation.stage, backend, requestBackend });
    if (error) return failure(error, { agentId, observation });
    const requestId = randomUUID();
    const start = runtimeRepairCommand({ agentId, interactionProfile: intent.sourceInteractionProfile,
      sourceRevision: intent.sourceSelectionRevision, operationId: repair.operationId,
      idempotencyKey: requestId, backendId: backend.profile.id });
    return {
      ...base, ok: true, state: "preview", backendExecution: "not_requested",
      agentId, backend: report.backend, observation,
      continuation: {
        kind: "runtime_repair", targetInteractionProfile: intent.sourceInteractionProfile,
        expectedSourceRevision: intent.sourceSelectionRevision, expectedOperationId: repair.operationId,
        requestId, start, retry: [...start],
        ...(permissionOverride === undefined ? {} : permissionTarget({ agentId, permissionOverride,
          launchSelection: intent.sourceLaunchSelection, backendId: backend.profile.id })),
        status: ["runtime", "get", agentId, "--backend", backend.profile.id, "--json"],
      },
    };
  }
  const stopped = agentRuntimeRestartableClosedSource(observation);
  if (stopped) {
    // The same successor transition the app uses to restart a closed Agent.
    // The backend resumes the stopped source's retained conversation.
    const requestId = randomUUID();
    const start = ["runtime", "switch", agentId, RUNTIME_TARGETS[stopped.interactionProfile],
      "--expected-revision", String(stopped.selectionRevision),
      "--idempotency-key", requestId, "--backend", backend.profile.id, "--json"];
    return {
      ...base, ok: true, state: "preview", backendExecution: "not_requested",
      agentId, backend: report.backend, observation,
      continuation: {
        kind: "runtime_restart", targetInteractionProfile: stopped.interactionProfile,
        expectedSourceRevision: stopped.selectionRevision, requestId, start, retry: [...start],
        status: ["runtime", "get", agentId, "--backend", backend.profile.id, "--json"],
      },
    };
  }
  const chat = agentRuntimeChatBinding(observation);
  if (chat) {
    // A stable Chat selection says nothing about its provider process. The
    // backend's recover, which the app uses too, relaunches it on the same
    // conversation only when it no longer finds it running.
    const requestId = randomUUID();
    const start = ["runs", "resume", agentId, "--confirm-restart", "--backend", backend.profile.id, "--json"];
    return {
      ...base, ok: true, state: "preview", backendExecution: "not_requested",
      agentId, backend: report.backend, observation,
      continuation: {
        kind: "runtime_recover", expectedBinding: chat, requestId, start, retry: [...start],
        status: ["runtime", "get", agentId, "--backend", backend.profile.id, "--json"],
      },
    };
  }
  const selected = observation.receipt?.authority;
  const source = selected?.authority;
  const binding = source?.binding;
  if (observation.state !== "stable" || selected?.interactionProfile !== "native_cli" ||
      binding?.runtimeKindId !== "runtime.hmux" || binding.agentId !== agentId ||
      ![binding.sessionId, source.runtimeWorkspaceId].every((id) => typeof id === "string" && id.length > 0)) {
    return failure(nativeSourceUnavailable(observation), { agentId, observation });
  }
  if (backend.profile.transport.kind !== "local") {
    return failure({ code: "rehost_preview_local_only",
      message: permissionOverride !== undefined
        ? "This Agent is already set to this permission mode. Only its backend's host can show whether it runs. Nothing was restarted."
        : "This Agent's native source runs on its backend's host, where Hmux starts and observes the " +
        `restart. Run dure runs resume ${agentId} on that host. Nothing was started.` }, { agentId, observation });
  }
  const sourceSessionId = binding.sessionId;
  const sourceWorkspaceId = source.runtimeWorkspaceId;
  const held = await heldManagedRehost({ sessionId: sourceSessionId, workspaceId: sourceWorkspaceId, command, run });
  if (held?.unconfirmed) {
    return failure({ code: "rehost_source_operation_unconfirmed",
      message: `Hmux already holds a restart for this Agent's source (operation ${held.unconfirmed.join(", ")}) ` +
        "that this command cannot continue exactly. Nothing was started or published. Inspect it with " +
        `dure hmux rehost status --operation-id ${held.unconfirmed[0]} and dure runtime get ${agentId}; ` +
        "do not start another operation." }, { agentId, observation });
  }
  // A held operation already carries its own inputs. Otherwise a Host that is
  // gone, as after a reboot, cannot report its conversation, so the restart
  // carries the recorded one behind the native Host-absence fence.
  const sourceHost = held ? undefined : await observeSourceHost({
    source, sessionId: sourceSessionId, workspaceId: sourceWorkspaceId,
    conversationId: conversationId ?? binding.providerConversationId ?? observation.receipt?.providerConversationRef ?? null,
    command, run,
  });
  if (sourceHost?.state === "missing") {
    // Without its record Hmux can neither stop nor replace the source. The
    // Agent still has the conversation, so only another one can continue it.
    const resume = agentConversationResumeArgs(sourceHost.conversationId, observation.projectionContext, { newAgent: true });
    return failure({ code: "rehost_source_session_missing",
      message: `Hmux has no record of this Agent's session ${sourceSessionId} in workspace ${sourceWorkspaceId}, ` +
        "so it cannot be restarted in place. Nothing was started." +
        (resume ? ` Continue its conversation in a new Agent with ${dureCommandLine(resume)}` : "") },
    { agentId, observation });
  }
  // It runs in the permission mode asked for, so repeating that restart does
  // nothing.
  if (permissionOverride !== undefined && sourceHost?.state === "running") {
    return { ...base, ok: true, state: "unchanged", backendExecution: "not_requested",
      agentId, backend: report.backend, observation };
  }
  if ((onlyIfEnded || permissionOverride !== undefined) && ["running", "unobserved"].includes(sourceHost?.state)) {
    return failure(notEnded(sourceHost.state, agentId), { agentId, observation });
  }
  const revision = observation.receipt?.selectionRevision;
  if (sourceHost?.state === "running" && Number.isSafeInteger(revision) && revision > 0 &&
      restartsAfterStop(backend.profile, report.backend)) {
    // A running Agent restarts between turns: the guarded restart the app's
    // Update agents sends. The backend refuses it while the Agent works;
    // the native start restarts it now.
    const start = ["runtime", "hibernate", agentId, "--expected-revision", String(revision), "--wake-after-stop",
      "--backend", backend.profile.id, "--json"];
    const now = [sourceSessionId, "--workspace", sourceWorkspaceId, "--operation-id", randomUUID()];
    return {
      ...base, ok: true, state: "preview", backendExecution: "not_requested",
      agentId, backend: report.backend, observation,
      continuation: {
        kind: "runtime_update", expectedSourceRevision: revision, start, retry: [...start],
        status: ["runtime", "get", agentId, "--backend", backend.profile.id, "--json"],
        // Hmux's restart, and the publication that names its new session.
        restartNow: {
          start: ["hmux", "rehost", "start", ...now, "--confirm-restart", "--json"],
          publish: ["hmux", "rehost", "publish", agentId, "--from-session", ...now,
            "--backend", backend.profile.id, "--json"],
        },
      },
    };
  }
  // Before Hmux restarts anything: a held operation already restarted it.
  const unregistered = held ? undefined : await unregisteredAccount({ observation, backend, requestBackend });
  if (unregistered) return failure(unregistered, { agentId, observation });
  const hostAbsent = sourceHost?.state === "absent" ? sourceHost : undefined;
  if (hostAbsent && !hostAbsent.conversationId) {
    return failure({ code: "rehost_conversation_unknown",
      message: "This Agent's Hmux Host is gone, for example after a reboot, and no provider conversation ID was " +
        "saved, so it cannot be resumed exactly. Nothing was started. Open its pane to choose a conversation, or " +
        "start one with dure runs resume --conversation ID --provider ID --new-agent." }, { agentId, observation });
  }
  if (hostAbsent && !await supportsHostAbsentStart({ command, run })) {
    return failure({ code: "rehost_runtime_update_required",
      message: "This Agent's Hmux Host is gone, and this Hmux runtime cannot prove that before replacing it. " +
        "Update Dure and retry; nothing was started." }, { agentId, observation });
  }
  const operationId = held?.operationId ??
    (hostAbsent ? hostAbsentOperationId({ source, sessionId: sourceSessionId, workspaceId: sourceWorkspaceId }) : randomUUID());
  const identity = [sourceSessionId, "--workspace", sourceWorkspaceId, "--operation-id", operationId];
  const retry = ["hmux", "rehost", "retry", ...identity, "--confirm-restart", "--json"];
  return {
    ...base, ok: true, state: "preview", agentId, backend: report.backend, observation,
    continuation: {
      operationId, sourceSessionId, sourceWorkspaceId,
      ...(hostAbsent ? { sourceHost: "absent", expectedConversationId: hostAbsent.conversationId }
        : conversationId && sourceHost?.state === "exited" ? { expectedConversationId: conversationId }
          : sourceHost?.state === "running" ? { sourceHost: "running" } : {}),
      // Continuing a held operation never admits another one. The Host-absent
      // inputs are not hmux rehost start options; resume derives the same operation.
      start: held ? [...retry] : hostAbsent
        ? ["runs", "resume", agentId, "--confirm-restart", "--backend", backend.profile.id, "--json"]
        : ["hmux", "rehost", "start", ...identity, "--confirm-restart", "--json"],
      retry,
      status: ["hmux", "rehost", "status", ...identity, "--json"],
      publish: ["hmux", "rehost", "publish", agentId, "--from-session", ...identity,
        "--backend", backend.profile.id, "--json"],
      ...(held ? {
        retained: held,
        finish: managedRehostFinishCommand({ agentId, operationId, sourceSessionId, sourceWorkspaceId,
          backendId: backend.profile.id }),
      } : {}),
    },
  };
}

/** Recoveries the backend runs, by continuation kind: what it recovers, what
 * the command does, what its exact command must keep, and the command's label.
 * `transition` recoveries apply one revision-fenced runtime switch; a
 * `repeatable` one changes nothing when it is asked for again. Native rehost
 * has none of these. */
export const BACKEND_RECOVERY = {
  runtime_wake: { subject: "stopped runtime", label: "Wake",
    guidance: "The backend owns wake and binding publication.",
    retain: "Retain this exact operation, revision and request key." },
  runtime_restart: { subject: "stopped runtime", label: "Restart", transition: true,
    guidance: "This Agent is stopped. The backend restarts it with its retained conversation through the app's transition.",
    retain: "Retain this exact revision and request key." },
  runtime_permission: { subject: "launch settings", label: "Restart", transition: true,
    guidance: "The backend restarts this Agent with the permission mode you chose and keeps its conversation, account, " +
      "model and effort. While it works the backend refuses and stops nothing. The new process does not take over " +
      "background work it started, and a script among it may run on by itself." },
  runtime_repair: { subject: "unfinished runtime change", label: "Restart", transition: true,
    guidance: "A change to this Agent's runtime, such as an account switch, did not start its provider, so nothing is running and its queued input waits. The backend restarts it as it was before that change, with the same account, mode, folder and conversation, through the app's repair.",
    retain: "Retain this exact operation, revision and request key." },
  runtime_update: { subject: "running runtime", label: "Restart between turns",
    guidance: "This Agent is running. --confirm-restart restarts it between turns, once it rests, and keeps its " +
      "conversation. While it works the backend refuses: nothing is stopped, and nothing waits to try again.",
    retain: "Retain this exact revision." },
  runtime_recover: { subject: "Chat runtime", label: "Recover", repeatable: true,
    guidance: "This is a Chat Agent. If its provider process ended, the backend relaunches it on the same conversation, through the same recover the app uses. A provider that is still running is left as it is, so repeating this never restarts it." },
};

/** What a recovery that can leave a running provider alone did: a permission
 * mode it already runs in, or a Chat recover, which relaunches only a provider
 * the backend no longer finds running. */
export function formatRecoveryOutcome(report) {
  if (report.state === "unchanged") return ["It already runs in this permission mode, so nothing was restarted."];
  if (report.continuation?.kind !== "runtime_recover" || report.state !== "completed") return [];
  return [report.relaunched
    ? "Its provider had ended. The backend relaunched it on the same conversation."
    : "The backend finds its provider running, so nothing was restarted."];
}

/** What a recovery does, or undefined for a plain native rehost. */
export function recoveryGuidance(continuation) {
  const held = continuation.retained;
  const kind = BACKEND_RECOVERY[continuation.kind];
  if (kind) {
    return kind === BACKEND_RECOVERY.runtime_repair && continuation.permissionOverride
      ? `${kind.guidance} It starts in the permission mode you chose.` : kind.guidance;
  }
  if (held) {
    return held.nativeState === "running"
      ? `Hmux is still applying a restart of this Agent (operation ${held.operationId}). Finish waits for it and publishes it once; do not start another operation.`
      : `Hmux already restarted this Agent (operation ${held.operationId}), but its binding is not published yet. Finish publishes it once without restarting again.`;
  }
  if (continuation.sourceHost === "running") {
    return "This Agent is running, and its backend can't restart it between turns, so the restart stops its current step.";
  }
  return continuation.sourceHost === "absent"
    ? `This Agent's Hmux Host is gone, for example after a reboot. The restart starts a replacement on conversation ${continuation.expectedConversationId} once Hmux proves the old Host is gone; it never contacts that Host.`
    : undefined;
}

/** What a restart between turns leaves for whoever means to restart the
 * Agent now: Hmux's restart, then its publication. */
export const restartNowLines = ({ restartNow }) => [
  `Restart now, stopping its current step: ${dureCommandLine(restartNow.start)}`,
  `Then publish its new session: ${dureCommandLine(restartNow.publish)}`,
];

const RETAIN_ATTEMPT = "Retain these exact commands for this attempt; another name request proposes a different operation.";

export function formatManagedRecoveryCommands(continuation) {
  if (!continuation) return [];
  const backend = BACKEND_RECOVERY[continuation.kind];
  const held = continuation.retained;
  return [
    [recoveryGuidance(continuation) ?? RETAIN_ATTEMPT,
    ...(continuation.sourceHost === "running" ? [RETAIN_ATTEMPT] : []),
    ...(backend?.retain ? [backend.retain] : [])].join(" "),
    ...(continuation.finish ? [`Finish: ${dureCommandLine(continuation.finish)}`] : []),
    // A held operation's start is its retry; print it once.
    ...(held ? [] : [`${backend?.label ?? "Start"}: ${dureCommandLine(continuation.start)}`]),
    ...(continuation.restartNow ? restartNowLines(continuation) : []),
    `Status: ${dureCommandLine(continuation.status)}`,
    `Retry the original request after inspection: ${dureCommandLine(continuation.retry)}`,
    ...(continuation.publish ? [`Publish: ${dureCommandLine(continuation.publish)}`] : []),
  ];
}

export function formatNameCandidates(candidates = []) {
  return candidates.flatMap((candidate) => [
    `  ${candidate.name}\t${shortId(candidate.agentId)}\t${candidate.project ?? "-"}\t${candidate.providerId ?? "-"}\t${candidate.sessionId ?? "-"}`,
    `    ${dureCommandLine(candidate.retry)}`,
  ]);
}

export async function runManagedRehostPreview(opts, registryPath, resolveBackend, command) {
  const report = await collectManagedRehostPreview({
    opts, registry: loadSessionClientProjection({ registryPath }), resolveBackend, command,
  });
  const label = report.agentName || (report.name && report.name !== report.agentId ? report.name : null) || report.agentId;
  const okLines = report.ok
    ? [
      `Preview: ${label} (${agentRuntimeRestingSinceMs(report.observation) !== undefined ? "resting runtime"
        : BACKEND_RECOVERY[report.continuation.kind]?.subject ?? report.continuation.sourceSessionId})`,
      "Nothing was started or reserved. This is not proof of liveness or a recoverable conversation.",
      ...formatManagedRecoveryCommands(report.continuation),
    ]
    : [];
  const output = opts.json ? JSON.stringify(report) : report.error?.code === "provider_service_ended" ? report.error.message : report.ok
    ? (label !== report.agentId ? withAgentId(okLines, { agentId: report.agentId }) : okLines).join("\n")
    : [`${report.error.remoteCode ?? report.error.code}: ${report.error.message}`,
      ...formatNameCandidates(report.error.candidates), "No runtime execution was requested."].join("\n");
  (report.ok ? process.stdout : process.stderr).write(`${output}\n`);
  if (!report.ok) process.exitCode = 1;
}
