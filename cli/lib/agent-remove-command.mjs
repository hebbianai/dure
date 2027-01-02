import { missingOptionValue } from "./option-value.mjs";
import { randomUUID } from "node:crypto";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendRequestFailure, CAPABILITY_MISSING } from "./backend-request-failure.mjs";
import { BackendTransportError, performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, agentNamedBackend, agentPlacement, matchingAgents } from "./client-registry.mjs";
import { callerAsClient, identifyCaller } from "./client-introduction.mjs";
import { conversationRequest, inspectConversation } from "./chat-input.mjs";
import { agentRuntimeChatBinding } from "./contracts/agent-runtime.mjs";
import { countQueuedMessages, sameRemovalPreview } from "./contracts/agent-removal.mjs";
import {
  canonicalAgentStopApplyRevisionV1,
  parseCanonicalAgentStopResultV1,
  projectCanonicalAgentStopV1,
} from "./contracts/agent-dispatch-stop.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { SCHEDULE_CLEANUP_CAPABILITY } from "./contracts/schedule-runtime.mjs";
import { listedNow, namesChanged, staleListMatches, unconfirmedNameBackend } from "./listed-agent-names.mjs";
import { loopbackFetch } from "./loopback-fetch.mjs";
import {
  checkedChoice, inspectAgentRuntime, listRunRecords, listedAgentsAmbiguity, runMatchedByName, selectRunRecord, uncheckedName, wholeAgentId,
} from "./run-agent-selection.mjs";
import { formatRunCandidates } from "./run-candidates.mjs";
import { localBackend } from "./run-parent.mjs";
import { shortForm } from "./short-id.mjs";

const STOP_CALLER_CAPABILITY = "agent_runtime.stop.caller.v1";
const UNKNOWN_UNSENT = { queued: null, draft: false };

/** The optional caller fields and required capability for a backend stop or
 * removal when this process runs inside an agent and `backend` understands
 * them: `caller` on the local backend, `callerClient` on an SSH backend with
 * a client outbox. */
export async function stopCallerFields(backend, { environment = process.env, identify } = {}) {
  const supported = (backend?.profile?.expected?.capabilities ?? []).includes(STOP_CALLER_CAPABILITY);
  if (!supported) return { body: {}, capabilities: [] };
  if (localBackend(backend)) {
    const caller = callerClaim(environment);
    return caller ? { body: { caller }, capabilities: [STOP_CALLER_CAPABILITY] } : { body: {}, capabilities: [] };
  }
  const callerClient = await callerAsClient(backend, { environment, ...(identify ? { identify } : {}) })
    .catch(() => undefined);
  return callerClient
    ? { body: { callerClient }, capabilities: [STOP_CALLER_CAPABILITY] }
    : { body: {}, capabilities: [] };
}

export const AGENT_REMOVE_HELP = `Usage:
  dure remove <agent-name-or-id> [--target-panel-id ID] [--backend ID] --yes [--json]
  dure remove <agent-id> <agent-id>... [--backend ID] --yes [--json]

With several arguments, use whole Agent IDs only. Confirm once for all of them.
Each ID gets its own result, even after a failure. --json returns an array of
receipts. Exit 1 means at least one removal failed.

Stop each Agent and remove its registration and panes for good. Workspaces,
worktrees and conversation history are preserved, but the Agent cannot restart in
place, and its manager, children, unread Messages and goal don't follow its
conversation to another Agent. To end only its session, use dure stop. To
change its account, use dure runs switch-account and don't stop it first.
dure runs resume AGENT_ID names its conversation to continue in a new Agent.
Use project/name for ambiguous names. The first 6 or more characters of an
Agent ID select it; a word that is also another Agent's name selects neither.
The Dure app selected by DURE_APP_CHANNEL routes each Agent it presents to its
owning backend. A Run the app has not opened, such as a schedule occurrence or a
headless Run on a remote backend, or any Run on a host without the Dure app, is
removed through its Run record on the backend selected by --backend,
DURE_BACKEND_PROFILE or the local backend; select it by its Agent ID, operation
ID or Run name. project/name and --target-panel-id need the app.
Omit --yes only in an interactive terminal to confirm there.
A Run whose Agent never started is ended as failed and removed the same way.
Uses dispatch.stop for backend-owned Agents; no /exit or terminal key injection.
After an uncertain response, retry the same Agent ID to reconcile the recorded
stop before cleanup. A successful receipt confirms cleanup; a failure does not.
JSON uses dure.agent-stop/v1. Exit 0 means cleaned; exit 1 means failed.`;

/** The options of `dure remove` and `dure stop`: the Agent by argument or
 * --name, and the switches in `flags` besides --yes and --json. */
export function parseAgentEndOptions(args, { command, help, flags = {} }) {
  if (args.length === 0 || args.length === 1 && ["--help", "-h", "help"].includes(args[0])) {
    return { help: true };
  }
  const switches = { "--yes": "yes", "--json": "json", ...flags };
  const options = { rest: [command] };
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === "--") {
      options.rest.push(...args.slice(index + 1));
      break;
    }
    if (Object.hasOwn(switches, arg)) {
      const key = switches[arg];
      if (options[key]) throw new Error(help);
      options[key] = true;
    } else if (["--name", "--target-panel-id", "--backend"].includes(arg)) {
      const key = { "--name": "name", "--target-panel-id": "targetPanelId", "--backend": "backend" }[arg];
      const value = args[++index];
      if (value === undefined) throw new Error(missingOptionValue(arg));
      if (options[key] !== undefined || !value?.trim() || value.startsWith("--")) throw new Error(help);
      options[key] = value;
    } else if (arg.startsWith("-")) {
      throw new Error(`Unsupported ${command} option: ${arg}\n${help}`);
    } else options.rest.push(arg);
  }
  if (command === "remove" && options.rest.length > 2) {
    const ids = options.rest.slice(1);
    if (options.name || options.targetPanelId || !ids.every(isDureDomainIdV1) || new Set(ids).size !== ids.length) {
      throw new Error(help);
    }
    return { ...options, ids };
  }
  if (options.rest.length !== (options.name ? 1 : 2) || !(options.name ?? options.rest[1])?.trim()) {
    throw new Error(help);
  }
  return options;
}

export const parseAgentRemoveCommand = (args) => parseAgentEndOptions(args, { command: "remove", help: AGENT_REMOVE_HELP });

/** The Agent a parsed command selects, and the pane it names, if any. */
export function agentEndRequest(options) {
  return { selector: (options.name ?? options.rest[1]).trim(),
    ...(options.targetPanelId ? { targetPanelId: options.targetPanelId } : {}) };
}

export function onOtherBackend(agent, backendId) {
  const placed = agentNamedBackend(agent);
  return { code: "agent_on_other_backend", message: `${agentDisplayName(agent) ?? agent.id} doesn't run on backend ${backendId}. ` +
    `Repeat the command ${placed ? `with --backend ${placed}` : "without --backend"}.` };
}

const NO_APP_PRESENTATION = new Set(["pane_not_found", "app_server_not_found"]);

/** Stands in for the app's answer on a host that runs no Dure app, such as a
 * headless remote host: nothing there presents the Agent. */
export function appServerMissingReceipt() {
  return { ok: false, error: { code: "app_server_not_found",
    message: "The Dure app server was not found. Without the app, this reaches only a Run record " +
      "selected by Agent ID, operation ID or Run name on the backend selected by --backend, DURE_BACKEND_PROFILE " +
      "or the local backend." } };
}

/** The app presents no Agent for this selector, or no app runs here. A Run
 * launched without the app, such as a schedule occurrence, is owned by its
 * backend Run record until `dure runs open` presents it, so the stop continues
 * there. */
export function removesRunRecord(receipt, { targetPanelId }) {
  return receipt?.ok === false && NO_APP_PRESENTATION.has(receipt.error?.code) &&
    !targetPanelId;
}

/** The app's stop receipt. The app owns an Agent it presents: it stops it and
 * removes its panes. */
async function requestAppStop(appServer, { selector, targetPanelId, agentId, backendId, caller, callerClient, preview, expected }, requestApp) {
  let response;
  try {
    const path = preview ? "/hmux/stop/preview" : "/hmux/stop";
    response = await requestApp(`http://127.0.0.1:${appServer.port}${path}`, {
      method: "POST",
      headers: { Authorization: `Bearer ${appServer.token}`, "Content-Type": "application/json" },
      // Older apps require a name and refuse this exact-ID form. Never let
      // one interpret a missing ID as another Agent's name.
      body: JSON.stringify({
        ...(agentId ? { agentId, backendProfileId: backendId } : { name: selector }),
        ...(targetPanelId ? { targetPanelId } : {}),
        ...(preview ? {} : { confirm: true, expected }),
        ...(caller ? { caller } : {}),
        ...(callerClient ? { callerClient } : {}),
      }),
    });
  } catch (error) {
    return { httpOk: false, receipt: { ok: false, error: { code: "app_server_request_failed",
      message: `App server request failed: ${error.message}` } } };
  }
  return { httpOk: response.ok, receipt: await response.json().catch(() => null) };
}

/** Stops one Agent for good and returns its dure.agent-stop/v1 report. The app,
 * when one runs here, removes an Agent it presents; any other Run is removed
 * through its Run record on the backend `resolveBackend` selects. `dure
 * remove` and every bulk removal go through here. */
export async function collectAgentRemoval(options) {
  const { selector: typed, targetPanelId, resolveBackend: selectBackend, registry, backendId,
    requestBackend = performBackendProfileRequest } = options;
  const onBackend = (agent) => backendId === undefined || (agentPlacement(agent) ?? "local") === backendId;
  if (options.agentId) {
    if (backendId !== undefined && !options.cleanup) {
      const listed = (registry ?? options.loadRegistry?.())?.agents?.filter((agent) => agent.id === options.agentId);
      if (listed?.length === 1 && !onBackend(listed[0])) {
        return agentStopReport({ ok: false, error: onOtherBackend(listed[0], backendId) }, true);
      }
    }
    return removeSelectedAgent(options);
  }
  const selected = new Map();
  const resolveBackend = (id = backendId) => {
    if (!selected.has(id)) selected.set(id, Promise.resolve().then(() => selectBackend(id)));
    return selected.get(id);
  };
  const backendOf = (agent) => resolveBackend(agent ? agentNamedBackend(agent) : undefined);
  const retry = (agentId) => ["remove", agentId, ...(backendId ? ["--backend", backendId] : []), "--yes"];
  // A pane means the Agent it shows, by the list alone.
  const now = targetPanelId ? registry : await listedNow({
    registry,
    selector: typed,
    requestBackend,
    ...(backendId !== undefined
      ? { backend: await resolveBackend(backendId).catch((error) => ({ error })) }
      : { backendOf }),
  });
  // The app selects by name and whole ID, so the beginning of an ID first
  // becomes the whole ID it selects among the app's list and the records. A
  // backend that can't be reached leaves it as typed, and the removal below
  // reports that backend as it does for any selector.
  const incomplete = backendId !== undefined && ["partial", "invalid"].includes(now?.state);
  const whole = targetPanelId || incomplete || !shortForm(typed) ? {} : await resolveBackend().then((backend) => wholeAgentId({
    selector: typed, registry: now, backend, requestBackend, retry }))
    .catch(() => ({}));
  if (whole.error) return agentStopReport({ ok: false, error: whole.error }, true);
  const listed = matchingAgents(now, whole.agentId ?? typed);
  const here = listed.filter(onBackend);
  const elsewhere = here.length === 0 && listed.length === 1 ? listed[0] : undefined;
  if (elsewhere && (targetPanelId || whole.agentId || typed === elsewhere.id || typed === elsewhere.sessionId)) {
    return agentStopReport({ ok: false, error: onOtherBackend(elsewhere, backendId) }, true);
  }
  if (incomplete && here.length && here[0].id !== typed) {
    return agentStopReport({ ok: false, error: uncheckedName(here[0], typed, retry) }, true);
  }
  if (targetPanelId && backendId !== undefined) {
    if (here.length !== 1) return agentStopReport(removalChanged(), true);
    return removeSelectedAgent({ ...options, resolveBackend, agentId: here[0].id });
  }
  const named = whole.agentId || targetPanelId ? [] : here;
  const choice = named.length === 1
    ? await checkedChoice({ selector: typed, agent: named[0], registry: now,
      backend: backendId !== undefined ? await resolveBackend(backendId).catch(() => undefined) : undefined,
      resolveBackend: backendOf, requestBackend, retry, strict: true })
    : named.length > 1
      ? { error: await listedAgentsAmbiguity({ selector: typed, registry: now, agents: named, retry, backendOf, requestBackend }) } : null;
  if (choice?.error) return agentStopReport({ ok: false, error: choice.error }, true);
  const runFallback = {
    appServer: options.appServer,
    requestApp: options.requestApp,
    registry: now,
    strict: !targetPanelId && !whole.agentId,
    scopedBackend: backendId !== undefined,
    environment: options.environment,
    identify: options.identify,
    preview: options.preview,
    expected: options.expected,
  };
  // A name can be stale, scoped to another backend, or another Agent's ID.
  // Resolve it on the backend before asking the app about that exact Agent.
  const collision = choice && !choice.agent;
  const unlisted = !whole.agentId && !targetPanelId && !named.length;
  if (collision || (unlisted && (backendId !== undefined || staleListMatches(now, typed)))) {
    const appReceipt = options.appServer
      ? { ok: false, error: { code: "pane_not_found", message: `No Agent named ${typed} exists.` } }
      : appServerMissingReceipt();
    const result = await collectRunRecordRemoval({ ...runFallback, selector: typed, appReceipt, requestBackend,
      resolveBackend: collision ? () => backendOf(named[0]) : resolveBackend });
    if (elsewhere && removesRunRecord(result, {})) return agentStopReport({ ok: false, error: onOtherBackend(elsewhere, backendId) }, true);
    return agentStopReport(result, true, options.preview);
  }
  // When any listed name changed, pass the selected Agent's exact ID so the
  // app cannot interpret the word for another Agent.
  if (backendId !== undefined && !targetPanelId) {
    const agentId = choice?.agent?.id ?? whole.agentId;
    if (!agentId) return agentStopReport(removalChanged(), true);
    return removeSelectedAgent({ ...options, resolveBackend, ...runFallback, agentId, selector: agentId });
  }
  const selector = choice?.agent && namesChanged(now) ? choice.agent.id : whole.agentId ?? typed;
  const targetKnownLocal = knownLocalTarget({ backendId, choice, registry: now, selector });
  return removeSelectedAgent({ ...options, resolveBackend, selector, targetKnownLocal, ...runFallback });
}

/** Whether the stop target is known to run on this computer's local backend.
 * Only then can `/hmux/stop` skip looking up `callerClient`; any remote or
 * unlisted target fetches `callerClient` when running inside an agent, and the
 * app selects `caller` or `callerClient` from its exact route authority. */
function knownLocalTarget({ backendId, choice, registry, selector, agentId }) {
  if (backendId !== undefined) return backendId === "local";
  const agent = choice?.agent
    ?? (registry?.state === "available" && (agentId || selector)
      ? matchingAgents(registry, agentId ?? selector).find((entry) => !agentId || entry.id === agentId)
      : undefined);
  return agent ? (agentPlacement(agent) ?? "local") === "local" : false;
}

async function appRemoval(request) {
  const { appServer, requestApp = loopbackFetch, selector, agentId, registry,
    environment = process.env, identify = identifyCaller } = request;
  const caller = appServer && !request.preview ? callerClaim(environment) : null;
  const local = request.targetKnownLocal ?? knownLocalTarget({ backendId: request.backendId, registry, selector, agentId });
  const callerClient = caller && !local ? await identify({ caller }).catch(() => undefined) : undefined;
  return appServer
    ? await requestAppStop(appServer, { ...request, caller: caller ?? undefined, callerClient }, requestApp)
    : { receipt: appServerMissingReceipt(), httpOk: false };
}

async function removeSelectedAgent(request) {
  const { appServer, selector, agentId, registry } = request;
  // The app can't pass a schedule's revision. Confirm it on the owning
  // backend first, then let the app reconcile that receipt and close panes.
  const guarded = request.cleanup && await collectRunRecordRemoval({ ...request, appReceipt: appServerMissingReceipt() });
  if (guarded && (!guarded.ok || !appServer)) return agentStopReport(guarded, true);
  // An older app cannot check an expected identity. Keep an unpresented
  // Run on its backend from preview through confirmation.
  const legacy = appServer && !appServer.capabilities?.includes("hmux.stop.preview_v1");
  const projection = legacy && (registry ?? request.loadRegistry?.());
  const listed = legacy ? matchingAgents(projection, agentId ?? selector).filter((agent) => !agentId || agent.id === agentId) : [];
  const unpresented = projection?.state === "available" && !listed.length && !request.targetPanelId;
  if (legacy && request.expected?.source === "run" && !unpresented) {
    return agentStopReport(removalChanged(), true);
  }
  if (unpresented && (request.preview || request.expected?.source === "run")) {
    return agentStopReport(await collectRunRecordRemoval({ ...request, appReceipt: appServerMissingReceipt() }), true, request.preview);
  }
  const unknown = legacy && (!listed.length || listed.some((agent) => agent.interactionProfile?.kind === "structured_protocol"))
    ? UNKNOWN_UNSENT : undefined;
  if (legacy && request.preview) return { ok: true, unsent: unknown };
  const { receipt, httpOk } = await appRemoval(request);
  const unlisted = removesRunRecord(receipt, request);
  if (guarded) {
    const report = agentStopReport(guarded, true);
    if (!unlisted && !agentStopReport(receipt, httpOk).ok) {
      report.note = "The app could not confirm closing the agent's panes.";
    }
    return report;
  }
  if (!unlisted) {
    const report = agentStopReport(receipt, httpOk, request.preview);
    return report.ok && report.dispatchStop && unknown && !report.unsent ? { ...report, unsent: unknown } : report;
  }
  return agentStopReport(await collectRunRecordRemoval({ ...request, appReceipt: receipt }), true, request.preview);
}

class RunRecordStopError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

function invalidStopReceipt() {
  return new RunRecordStopError("agent_dispatch_stop_response_invalid",
    "The backend returned an unexpected stop receipt. Inspect the Run with dure runs show before retrying.");
}

/** A preserve-workspace stop this command may confirm or resume. */
function appliesPreservingWorkspace(receipt) {
  const { kind } = projectCanonicalAgentStopV1(receipt);
  return receipt?.workspaceDisposition === "preserve" && (kind === "pending_confirmation" || kind === "resume_apply");
}

/** The backend refused a plan that no longer names the Agent's current
 * runtime, for example after the Agent moved to another Session generation. */
function refusedAsStalePlan(error) {
  return error instanceof BackendTransportError && error.code === "backend_transport_remote_error" &&
    error.details?.code === "agent_dispatch_stop_conflict" && error.details?.disposition === "stale_generation";
}

const DISCARD = "agent_spawn.discard";
const DISCARD_CAPABILITY = "agent_spawn.discard.v1";
/** Launch states whose agent may never have had a runtime to stop. */
const DISCARDABLE_LAUNCHES = new Set(["applying", "inspect_before_retry", "retry_required", "failed"]);

/** Ends a Run whose agent never got a runtime, or says why its removal is a
 * stop: `{ discarded }`, `{ outdated: true }` for a backend that can't
 * discard, or `{ unrecorded }`, the refusal of one that finds a session. */
async function discardRun(run, backend, requestBackend) {
  if (!DISCARDABLE_LAUNCHES.has(run.launchState)) return {};
  let receipt;
  try {
    const response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: DISCARD, requiredCapabilities: [DISCARD_CAPABILITY],
      body: { schemaVersion: 1, operationId: run.operationId },
    }, backend.transportOptions);
    receipt = response.result?.receipt;
  } catch (error) {
    if (CAPABILITY_MISSING.has(error?.code)) return { outdated: true };
    if (error?.details?.code === "agent_spawn_discard_runtime_present") return { unrecorded: error };
    throw error;
  }
  if (receipt?.operationId !== run.operationId || receipt.plan?.agentId !== run.agentId || receipt.state !== "failed") {
    throw invalidStopReceipt();
  }
  return { discarded: { operationId: run.operationId, launchState: receipt.state } };
}

const NOTHING_TO_STOP = new Set(["agent_dispatch_stop_runtime_not_found", "agent_dispatch_stop_ownership_unsupported"]);

/** Why a Run whose agent has no recorded runtime stays, when its stop can only
 * say that there is nothing to stop. */
function removalFailure(failure, { outdated, unrecorded }, profile) {
  if (!NOTHING_TO_STOP.has(failure.remoteCode)) return failure;
  if (unrecorded) return backendRequestFailure(unrecorded, profile);
  if (!outdated) return failure;
  return { ...failure, message: `${failure.message}. This backend can't remove an agent that never started. ` +
    `${backendUpdateAdvice(profile)}.` };
}

/** The app's answer, naming the backend that has no Run record for the
 * selector either, so a Run on another backend can be selected. */
function noRunRecord(appReceipt, backendId, selector) {
  return { ...appReceipt, error: { ...appReceipt.error,
    message: `${appReceipt.error.message} No Run record on backend ${backendId} matches ${selector} either; ` +
      "for a Run on another backend, select it with --backend ID." } };
}

/** Runs outside the app have no editor draft. Read only the selected
 * backend's conversation, including when its provider has yet to wake. */
async function runRemovalChat(backend, requestBackend, agentId) {
  const capabilities = backend.profile.expected?.capabilities ?? [];
  if (!capabilities.includes("agent_runtime.projection.inspect")) return UNKNOWN_UNSENT;
  const scope = { backend, requestBackend };
  const { observation } = await inspectAgentRuntime(scope, agentId);
  return unsentChat(scope, agentId, observation);
}

export async function unsentChat(scope, agentId, observation) {
  const profile = observation?.receipt?.authority?.interactionProfile ??
    observation?.targetInteractionProfile ?? observation?.source?.interactionProfile;
  if (profile === "native_cli") return;
  if (profile !== "structured_protocol") return UNKNOWN_UNSENT;
  const call = conversationRequest(scope);
  const binding = agentRuntimeChatBinding(observation) ?? await inspectConversation(call, agentId).catch(() => undefined);
  const interactionSessionId = binding?.interactionSessionId;
  const read = async (afterSequence) =>
    (await call("agent_conversation.read_queue", { schemaVersion: 1, interactionSessionId, afterSequence })).page;
  const queued = interactionSessionId ? await countQueuedMessages(read, interactionSessionId) : null;
  return { interactionSessionId, queued, draft: false };
}

function removalChanged() {
  return { ok: false, error: { code: "agent_dispatch_stop_conflict",
    message: "The Agent or its unsent messages changed. Confirm removal again." } };
}

/** Stops one unpresented Run through its backend's dispatch.stop journal,
 * keeping its workspace: the status → preview → apply sequence the app runs for
 * an Agent it presents, without a presentation to clean up. Returns the app's
 * answer, naming the selected backend, when it has no Run record for the
 * selector. */
export async function collectRunRecordRemoval({
  agentId, selector = agentId, appReceipt, appServer, requestApp, resolveBackend, requestBackend = performBackendProfileRequest,
  registry, strict = false, scopedBackend = false, environment = process.env, identify, cleanup,
  preview: previewOnly = false, expected,
}) {
  let backend;
  let agent;
  let receipt;
  let undiscarded = {};
  try {
    backend = await resolveBackend();
    if (!backend?.profile || backend.error) {
      return { ok: false, error: backendRequestFailure(backend?.error, backend?.profile) };
    }
    const listed = await listRunRecords({ backend, requestBackend, selector });
    if (listed.error) return { ok: false, error: listed.error };
    if (agentId && !listed.page.runs.some((run) => run.agentId === agentId)) {
      return { ok: false, error: { code: "agent_id_not_found",
        message: `No Agent has the exact ID ${agentId} on backend ${backend.profile.id}. Use whole Agent IDs for multiple removals.` } };
    }
    const retry = (id) => ["remove", id, "--backend", backend.profile.id, "--yes"];
    const selection = await selectRunRecord({ page: listed.page, selector, backend, requestBackend, retry });
    if (selection.error) return { ok: false, error: selection.error };
    const run = selection.run;
    if (run && scopedBackend && ["partial", "invalid"].includes(registry?.state) &&
      ![run.agentId, run.operationId].includes(selector)) {
      return { ok: false, error: uncheckedName({ id: run.agentId }, selector, retry, backend) };
    }
    if (run && strict && !agentId && runMatchedByName(run, selector)) {
      const unconfirmed = unconfirmedNameBackend(registry, scopedBackend ? { backend } : {});
      if (unconfirmed) return { ok: false, error: uncheckedName({ id: run.agentId }, selector, retry, unconfirmed.backend) };
    }
    // A missing list entry can still have an app draft. A Chat without
    // a Run can be addressed by its whole ID on the selected backend.
    const exactId = run?.agentId ?? (scopedBackend && isDureDomainIdV1(selector) &&
      !matchingAgents(registry, selector).length ? selector : undefined);
    if (!agentId && exactId && appServer?.capabilities?.includes("hmux.stop.preview_v1")) {
      const { receipt, httpOk } = await appRemoval({ appServer, requestApp, environment, identify,
        agentId: exactId, backendId: backend.profile.id, expected, preview: previewOnly });
      if (!removesRunRecord(receipt, {})) return agentStopReport(receipt, httpOk, previewOnly);
    }
    if (!run) return noRunRecord(appReceipt, backend.profile.id, selector);
    if (cleanup && (run.operationId !== cleanup.operationId || run.agentId !== agentId || run.launchState !== "succeeded")) {
      return { ok: false, error: { code: "agent_dispatch_stop_conflict", message: "The scheduled Run changed." } };
    }
    agent = { id: run.agentId, name: run.name };
    const chat = cleanup ? undefined : await runRemovalChat(backend, requestBackend, run.agentId);
    const unsent = chat ? { queued: chat.queued, draft: false } : undefined;
    const current = { source: "run", backendProfileId: backend.profile.id, agentId: run.agentId,
      operationId: run.operationId, ...chat };
    if (previewOnly) return { ok: true, agent, preview: current, unsent };
    if (expected !== undefined && !sameRemovalPreview(expected, current)) return removalChanged();
    const { discarded, ...left } = await discardRun(run, backend, requestBackend);
    if (discarded) return { ok: true, discarded, agent };
    undiscarded = left;
    const stopCaller = await stopCallerFields(backend, { environment, identify });
    const request = async (operation, body, extraCapabilities = []) => {
      const response = await requestBackend(backend.profile, {
        requestId: randomUUID(), operation, requiredCapabilities: [operation, ...extraCapabilities], body,
      }, backend.transportOptions);
      const parsed = parseCanonicalAgentStopResultV1(response.result, run.operationId);
      if (parsed === undefined || (parsed && parsed.agentId !== run.agentId)) throw invalidStopReceipt();
      return parsed;
    };

    const preview = async () => {
      const planned = await request("dispatch.stop.preview", {
        schemaVersion: 1, spawnOperationId: run.operationId, workspaceDisposition: "preserve",
      });
      if (planned?.workspaceDisposition !== "preserve") throw invalidStopReceipt();
      return planned;
    };
    const apply = async (planned) => {
      // The backend fenced this apply by plan token and journal revision; its
      // answer is authoritative, so an unusual echo never strands a stop that
      // already ran.
      const applied = await request("dispatch.stop.apply", {
        schemaVersion: 1, operationId: planned.operationId, planToken: planned.planToken,
        expectedJournalRevision: canonicalAgentStopApplyRevisionV1(planned),
        ...stopCaller.body,
        ...(cleanup ? { cleanup: cleanup.revision } : {}),
      }, cleanup ? [...stopCaller.capabilities, SCHEDULE_CLEANUP_CAPABILITY] : stopCaller.capabilities);
      return applied ?? planned;
    };

    receipt = await request("dispatch.stop.status", { schemaVersion: 1, spawnOperationId: run.operationId });
    const observed = projectCanonicalAgentStopV1(receipt).kind;
    if (observed === "resume_apply" && receipt.workspaceDisposition !== "preserve") {
      throw new RunRecordStopError("agent_dispatch_stop_failed",
        "An existing stop removes the workspace; resume it through its original cleanup flow");
    }
    const savedPlan = observed === "pending_confirmation" && appliesPreservingWorkspace(receipt);
    if (observed !== "forget_presentation" && !appliesPreservingWorkspace(receipt)) receipt = await preview();
    if (appliesPreservingWorkspace(receipt)) {
      try {
        receipt = await apply(receipt);
      } catch (error) {
        // A saved plan that was never authorized admitted no effects. When the
        // Agent's runtime has moved on since it was planned, a fresh preview
        // supersedes it; a refused fresh plan or an authorized stop is reported.
        if (!savedPlan || !refusedAsStalePlan(error)) throw error;
        receipt = await preview();
        if (appliesPreservingWorkspace(receipt)) receipt = await apply(receipt);
      }
    }
    if (projectCanonicalAgentStopV1(receipt).kind !== "forget_presentation") {
      return { ok: false, dispatchStop: receipt, agent, error: { code: `agent_dispatch_stop_${receipt.status}`,
        message: "The backend retained the Run's runtime. Inspect it with dure runs show before retrying." } };
    }
    return { ok: true, dispatchStop: receipt, agent, ...(unsent ? { unsent } : {}) };
  } catch (error) {
    const failure = error instanceof RunRecordStopError
      ? { code: error.code, message: error.message }
      : backendRequestFailure(error, backend?.profile);
    if (cleanup && refusedAsStalePlan(error)) failure.message = "The agent changed or is in use. Run schedule prune again to review it.";
    return {
      ok: false,
      error: removalFailure(failure, undiscarded, backend?.profile),
      ...(receipt ? { dispatchStop: receipt } : {}),
      ...(agent ? { agent } : {}),
    };
  }
}

function agentStopReport(receipt, httpOk, preview = false) {
  const valid = receipt && typeof receipt === "object" && typeof receipt.ok === "boolean" &&
    (!receipt.ok || (preview ? isDureDomainIdV1(receipt.preview?.agentId)
      : receipt.dispatchStop || receipt.stop || receipt.cleanup || receipt.discarded ||
        (receipt.removed?.agentIds?.length === 1 && receipt.removed.agentIds[0] === receipt.agent?.id)));
  return {
    ...(valid ? receipt : { error: { code: "agent_stop_response_invalid", message: "The app did not return a stop receipt. Inspect the Agent before retrying." } }),
    apiVersion: "dure.agent-stop/v1", ok: Boolean(httpOk && valid && receipt.ok),
  };
}

/** `name` is the selector typed, which no retry by a beginning repeats. */
export function formatAgentRemovalReport(report, name) {
  const result = formatRemovalResult(report, name);
  const notice = report.ok && unsentRemovalNotice(report.unsent, false);
  return notice ? `${result}\n${notice}` : result;
}

export function unsentRemovalNotice(unsent, asking) {
  if (!unsent || (unsent.queued === 0 && !unsent.draft)) return "";
  const { queued, draft } = unsent;
  if (asking) {
    const items = [];
    if (queued === null) items.push("any unsent messages");
    else if (queued) items.push(queued === 1 ? "1 unsent message" : `${queued} unsent messages`);
    if (draft) items.push("your draft");
    return `You’ll lose ${items.join(" and ")}. Copy anything you need first.`;
  }
  if (queued === null) {
    const subject = draft ? "A draft and any unsent messages" : "Any unsent messages";
    return `${subject} were lost. The queue count was unavailable.`;
  }
  const messages = queued === 1 ? "1 message" : `${queued} messages`;
  const subject = queued ? messages + (draft ? " and a draft" : "") : "A draft";
  const plural = queued + Number(draft) > 1;
  return `${subject} ${plural ? "were" : "was"} not sent.`;
}

function formatRemovalResult(report, name) {
  if (!report.ok) {
    return [`${report.error?.code ?? "agent_stop_failed"}: ${report.error?.message ?? "Agent cleanup failed"}`,
      ...formatRunCandidates(report.error?.candidates, { short: true, besides: [name] })].join("\n");
  }
  const label = report.agent?.name ?? name;
  if (report.removed) return `${label} removed. Its workspace and conversation are kept.`;
  if (report.dispatchStop) {
    const kept = report.dispatchStop.workspaceDisposition === "preserve" ? "; workspace preserved" : "";
    return `${label} stopped and removed (${report.dispatchStop.status})${kept}${report.note ? " — " + report.note : ""}`;
  }
  if (report.discarded) return `${label} removed; it never started. Its worktree and branch are kept.`;
  if (report.cleanup) return `${label} exited registration cleaned (${report.cleanup.sourceState || report.cleanup.reason}, ${report.cleanup.sessionId}, ${report.cleanup.workspaceId})`;
  return `${label} provider stopped (${report.stop.outcome}, ${report.stop.sessionId}, ${report.stop.workspaceId})`;
}
