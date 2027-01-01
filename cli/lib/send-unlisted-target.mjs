import { recordedSendDelivery } from "./send-delivery.mjs";
import { askingFirstPrompt, firstPromptLines, supportsFirstPrompt } from "./run-first-prompt.mjs";
import { chooseLiveAgent } from "./live-agent-choice.mjs";
import { locateAgent } from "./agent-current-session.mjs";
import { runtimeWakeArgs, wakeAgentRuntime } from "./agent-runtime-command.mjs";
import { readPastBackendSwitch } from "./backend-admission.mjs";
import { CAPABILITY_MISSING, backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { conversationRequest, inspectChatInput, inspectConversation, sendChatInput, supportsInputWait } from "./chat-input.mjs";
import { sendTrackedChatInput } from "./chat-input-tracking.mjs";
import { queuedReceiptNotice, queueWaitNotice, readQueueWait } from "./chat-queue-wait.mjs";
import { toClientRoutes } from "./client-outbox-send.mjs";
import { INVALID_STRUCTURED_PROJECTION, agentDisplayName, qualifiedAgentName } from "./client-registry.mjs";
import {
  agentRuntimeChatBinding, agentRuntimeSourceUnavailableReason, agentRuntimeTerminalSession, agentRuntimeWakeTarget,
} from "./contracts/agent-runtime.mjs";
import { personAtTerminal } from "./contracts/caller-agent-environment.mjs";
import { isDureBackendProfileIdV1, isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { dureCommandLine, quoteArgument } from "./dure-command-line.mjs";
import { ManagedRuntimeRecoveryIncompleteError } from "./managed-runtime-recovery.mjs";
import { chatCommandRefusal, providerCommandName } from "./provider-command.mjs";
import {
  agentProjectName, ambiguousSelectionText, inspectAgentRuntime, runtimeStateLabel,
} from "./run-agent-selection.mjs";
import { refusalLabel } from "./runtime-source-busy.mjs";
import { hasNoSendBackend, requireSendBackend } from "./send-backend-refusal.mjs";
import {
  OUTCOME_UNKNOWN, SendFailure, invalidSendArguments, requireChatInputKey, sendTargetUnavailable,
} from "./send-failure.mjs";
import { FIND_LIVE } from "./send-target-session.mjs";
import { sessionChatAgent } from "./session-chat-runtime.mjs";
import { sessionCensus, wholeSessionPair } from "./session-pair.mjs";
import { shortForm } from "./short-id.mjs";
import { limitResetTime } from "./usage-pace.mjs";

// `dure send` to a target the app's Agent list does not name: any target on a
// backend that runs without the app, or an Agent the app does not list. The
// backend's own records say what the target is, by the rules the app's list
// follows (locateAgent):
// - a Run name, project/name, Agent ID or Run operation ID names that Agent.
//   A name several Runs share selects the one Agent of them that runs now,
//   or the one in the sender's own project, or none. The receipt names the
//   Agent as project/name, by the project's name in the backend's records.
// - a Chat agent takes the text through its conversation (chat-input.mjs),
//   a tracked message too (chat-input-tracking.mjs), also when named by the
//   Session its Chat runtime runs in: that runtime's terminal does not feed
//   the conversation, so nothing is written there. One whose runtime is
//   dormant is woken first, through the backend's runtime wake the app uses
//   too (wakeAgentRuntime).
// - a terminal Agent takes it in the Session the backend binds it to now. One
//   that rests is woken by its backend for the message (sendToRestingAgent),
//   as is one the app lists whose Session ended when it began to rest.
// - anything else is an exact managed Session, written to as before. When the
//   backend knows no Agent by it, a failed Session lookup says so too.
// A submitted message to a Chat agent the app lists goes the same way, through
// the backend the list places it on (sendThroughBackend). One whose list entry
// is not a whole Chat profile is read there once by its exact Agent ID first
// (findListedChatAgent).

const unreadable = (target, error) => new SendFailure("dure_send_target_unreadable",
  `Could not ask the backend what ${target} is (${error?.code ?? "request_failed"}). Nothing was sent.`, { cause: error });

/** A send to a target that names several Agents, whether the app's list or
 * the backend's records name them (`ambiguity`, the selection's refusal):
 * nothing was sent, and each is listed with the send that selects only it. */
const ambiguousSendTarget = (ambiguity) =>
  new SendFailure("dure_send_target_ambiguous", ambiguousSelectionText(ambiguity, "Nothing was sent."));

/** The registered Agent a send names (chooseLiveAgent), or the name itself
 * as one its backend may know, or an exact Session ID. A name Agents in
 * several projects share means the sending Agent's own; one several running
 * Agents still share selects none. */
export async function sendTargetAgent(registry, query, { environment, targetBackend, requestBackend }) {
  const { agent, error } = await chooseLiveAgent({ selector: query, registry,
    callerSessionId: environment.HMUX_SESSION_ID, retry: (agentId) => ["send", agentId], backendOf: targetBackend, requestBackend });
  if (error) throw ambiguousSendTarget(error);
  return agent ?? query;
}

/** The Agent a Run name, project/name, Agent ID or Run operation ID names,
 * with its runtime observation and the name of its project. When the target
 * may still be a Session: `{ notFound }`, the backend's answer that it runs
 * no such Agent, or `{}` when it cannot look one up. A selector that cannot
 * be a Session ID (such as a multi-word name or `project/name`) stops here,
 * carrying any configured-backend or `--to-client` route hints. */
async function namedAgent(target, scope, environment, retry, routeScope) {
  const { agent, observation, error, unread } = await locateAgent({ selector: target, retry, ...scope, environment })
    .catch((failure) => ({ error: failure }));
  if (unread) throw unreadable(target, error);
  if (error?.code === "run_not_found" || CAPABILITY_MISSING.has(error?.code)) {
    if (isDureDomainIdV1(target)) return error.code === "run_not_found" ? { notFound: error } : {};
    const base = isBackendRequestError(error)
      ? `${backendRequestFailure(error).message}. Nothing was sent.`
      : `${error.message ?? `The backend cannot find ${target} (${error.code}).`} Nothing was sent.`;
    const routes = error?.code === "run_not_found" ? await otherBackendRoutes(target, routeScope) : null;
    throw new SendFailure("dure_send_target_not_found", routes ? `${base} ${routes}` : base);
  }
  if (error?.code === "run_selector_ambiguous") throw ambiguousSendTarget(error);
  if (error) throw unreadable(target, error);
  const project = await agentProjectName(scope, agent, observation);
  return { agentId: agent.agentId, name: agent.name ?? agent.agentId, ...(project ? { project } : {}),
    observation };
}

/** The whole ID of the one Session of the backend that the beginning
 * `target`, as dure ls shows it, selects (wholeSessionPair), or null. A
 * listing that fails for now can't say that no Session has it, and the word
 * may mean an agent elsewhere too, so nothing is sent. */
async function sessionBeginning(target, scope) {
  if (!shortForm(target)) return null;
  let report;
  const { error, sessionId, workspaceId } = await wholeSessionPair({ sessionId: target, alone: true,
    list: async (keep) => (report = await sessionCensus(keep, scope)) });
  if (report.error && !CAPABILITY_MISSING.has(report.error.code)) throw unreadable(target, report.error);
  if (error) throw new SendFailure("dure_send_target_ambiguous", `${error.message}\nNothing was sent.`);
  return workspaceId === undefined ? null : sessionId;
}

const MAX_NAMED_BACKENDS = 5;

/** Routes to try when `target` is not on `backend`: other configured backend
 * profiles on this host (when `--backend` wasn't given) and `--to-client` /
 * `--via` routes when `backend` keeps a client outbox. */
async function otherBackendRoutes(target, { backend, environment, backendSpecified, listBackends }) {
  const parts = [];
  if (!backendSpecified && typeof listBackends === "function") {
    const listed = await Promise.resolve().then(() => listBackends()).catch(() => []);
    const others = Array.isArray(listed) ? listed.filter((id) => typeof id === "string" && id && id !== backend?.profile?.id) : [];
    const targetArgs = target.startsWith("-") ? ["--", target] : [target];
    if (others.length === 1) {
      parts.push(`If it runs on configured backend ${others[0]}, use ` +
        `${dureCommandLine(["send", "--backend", others[0], ...targetArgs])} (or list all with dure ls --all-backends --alive).`);
    } else if (others.length > 1) {
      const shown = others.slice(0, MAX_NAMED_BACKENDS).join(", ");
      const more = others.length > MAX_NAMED_BACKENDS ? ` and ${others.length - MAX_NAMED_BACKENDS} more` : "";
      const targetArg = target.startsWith("-") ? `-- ${quoteArgument(target)}` : quoteArgument(target);
      parts.push(`If it runs on another configured backend (${shown}${more}), find it with ` +
        `dure ls --all-backends --alive and send with dure send --backend <profile> ${targetArg}.`);
    }
  }
  const clientRoutes = toClientRoutes(target, { backend, environment });
  if (clientRoutes) parts.push(clientRoutes);
  return parts.length ? parts.join(" ") : null;
}

/** What `notFound` says of `target`, and the sends that reach it when it is
 * on another configured backend, on a computer that uses this backend, or on
 * another backend that computer uses. A Session bound to an Agent here
 * (`agentId`) is on none of them. */
async function notAgent({ message, agentId }, target, routeScope) {
  const routes = agentId === target ? await otherBackendRoutes(target, routeScope) : null;
  return routes ? `${message} ${routes}` : message;
}

/** The Agent whose Chat runtime runs in Session `target`, or null. A Session
 * the backend cannot show is left to the exact Session lookup, which says
 * why. */
async function chatRuntimeAgent(target, workspaceId, scope) {
  const { agentId, error } = await sessionChatAgent({ sessionId: target, workspaceId }, scope);
  if (error) throw unreadable(target, error);
  return agentId;
}

/** A printed command for `backend`, the one this send asked. */
export const commandOn = (args, backend) => dureCommandLine([...args,
  ...(isDureBackendProfileIdV1(backend?.profile?.id) ? ["--backend", backend.profile.id] : [])]);

/** What to do about an Agent whose runtime takes no input now: wake it where
 * it sleeps, follow the runtime change it is in (or restart one that did not
 * start), or look at its Run. */
function nextStep(agentId, observation, backend) {
  const wake = agentRuntimeWakeTarget(observation);
  if (wake) return wakeStep(agentId, wake, backend);
  if (observation?.state === "transitioning") return agentRuntimeSourceUnavailableReason(observation, backend?.profile?.id);
  return `See it with dure runs show ${agentId}.`;
}

/** The input route the backend's runtime view gives an Agent, now or once the
 * change it is in (such as a wake) finishes: "chat", "terminal", or undefined
 * for one it runs in neither (closed, unmanaged). Which conversation or
 * Session takes input is inputTarget's to say. */
function runtimeRoute(observation) {
  const profile = observation?.state === "transitioning" ? observation.targetInteractionProfile
    : observation?.receipt?.authority?.interactionProfile;
  return { structured_protocol: "chat", native_cli: "terminal" }[profile];
}

/** Where a named Agent takes input now: its conversation, or the Session
 * its terminal runs in. A Chat agent whose runtime is dormant takes it in its
 * conversation once its backend wakes it from where it stopped (`dormant`),
 * and a terminal Agent that rests has `dormant` too, without `chat`
 * (restingTerminal). An Agent that runs neither now gets nothing. */
function inputTarget({ agentId, observation, ...named }, backend) {
  const agent = { id: agentId, ...named };
  if (agentRuntimeChatBinding(observation)) return { ...agent, chat: true };
  const session = agentRuntimeTerminalSession(observation);
  if (session) return { ...agent, runtimeBinding: session };
  const dormant = agentRuntimeWakeTarget(observation);
  if (dormant && observation.targetInteractionProfile === "structured_protocol") {
    return { ...agent, chat: true, dormant };
  }
  const resting = restingTerminal(agent, observation);
  if (resting) return resting;
  throw sendTargetUnavailable(
    `${qualifiedAgentName(agent)} has no running chat or terminal on this backend ` +
    `(${runtimeStateLabel(observation)}). Nothing was sent. ${nextStep(agentId, observation, backend)}`);
}

/** `agent` with where its terminal rests (`dormant`), by its backend's
 * runtime view of it; null for one that doesn't rest in a terminal. */
export function restingTerminal(agent, observation) {
  const dormant = agentRuntimeWakeTarget(observation);
  return dormant && runtimeRoute(observation) === "terminal" ? { ...agent, dormant } : null;
}

/** The refusal of a send that can't wake the resting `agent`: one in a form
 * only a running terminal takes, or one whose backend or provider doesn't wake
 * for a message. */
export const restingRefusal = (agent, backend) => sendTargetUnavailable(
  `${qualifiedAgentName(agent)} has no running chat or terminal on this backend (resting). Nothing was sent. ` +
  wakeStep(agent.id, agent.dormant, backend));

const wakeStep = (agentId, dormant, backend) =>
  `Wake it with ${commandOn(runtimeWakeArgs(agentId, dormant), backend)}, then send again.`;

/**
 * What `typed` is on its backend: `{ agent }`, the Agent it names as `dure
 * send` reaches it, or the target itself as an exact Session; or
 * `{ refusal }` when nothing may be sent. A Chat agent is `chat: true` and
 * takes text, tracked or not, through its conversation, however it was named;
 * a terminal Agent has the `runtimeBinding` Session it runs in. An exact
 * Session the backend knows no Agent by has `notAgent`, which says so and how
 * an agent on a computer, or on another backend that computer uses, is
 * reached, for a lookup that does not show the Session either. On a machine without a backend there is no Agent to find,
 * so the target is an exact Session as before. A backend that cannot be used
 * now, such as one still starting, cannot say whether the target is the
 * Session a Chat agent's runtime runs in, whose terminal never feeds its
 * conversation: nothing is sent, and the refusal says to retry (#1893).
 */
export async function findUnlistedTarget(typed, { workspace, backendSpecified }, {
  backend, pickBackend, onBackend, requestBackend = performBackendProfileRequest, environment = process.env,
  listBackends, pause,
}) {
  if (hasNoSendBackend(backend)) {
    return { agent: typed };
  }
  try {
    return await readPastBackendSwitch(async (currentBackend) => {
      if (hasNoSendBackend(currentBackend)) return { agent: typed };
      requireSendBackend(currentBackend);
      const scope = { backend: currentBackend, requestBackend };
      const routeScope = { backend: currentBackend, environment, backendSpecified, listBackends };
      // A send that named its backend names it again in what it suggests.
      const retry = (agentId) => ["send", ...(backendSpecified ? ["--backend", currentBackend.profile.id] : []), agentId];
      let target = typed;
      let named = await namedAgent(target, scope, environment, retry, routeScope);
      const whole = named.agentId || workspace !== undefined ? null : await sessionBeginning(target, scope);
      if (whole) {
        target = whole;
        named = await namedAgent(target, scope, environment, retry, routeScope);
      }
      if (named.agentId) return { agent: inputTarget(named, currentBackend) };
      const chatAgentId = await chatRuntimeAgent(target, workspace, scope);
      if (chatAgentId) return { agent: { id: chatAgentId, name: chatAgentId, chat: true } };
      // A Session the backend lists is here, whether or not an Agent runs in it.
      if (whole || !named.notFound) return { agent: target };
      return { agent: target, notAgent: await notAgent(named.notFound, target, routeScope) };
    }, { backend, pickBackend, onBackend, pause });
  } catch (error) {
    if (error instanceof SendFailure) return { refusal: error };
    throw error;
  }
}

/**
 * An Agent the app lists with a Chat profile that is not whole, as the backend
 * the list places it on (or the app's own, when it names none) runs it now,
 * read once by its exact Agent ID; no name is resolved again and no other
 * backend is asked. `{ agent }`, the listed Agent as a Chat agent (`dormant`
 * when its backend wakes it first), when that read gives it a chat route;
 * otherwise `{ refusal }`, with nothing sent: the backend could not be read,
 * runs it in a terminal (the list names a chat), runs no chat for it, or has
 * its chat restarting (inputTarget says what to do). A conversation the entry
 * does name still fences the send (sendToChatAgent).
 */
export async function findListedChatAgent(listed, {
  backend, pickBackend, onBackend, requestBackend = performBackendProfileRequest, pause,
}) {
  const name = qualifiedAgentName(listed);
  try {
    return await readPastBackendSwitch(async (currentBackend) => {
      requireSendBackend(currentBackend);
      const { observation, error } = await inspectAgentRuntime({ backend: currentBackend, requestBackend }, listed.id);
      if (error) throw unreadable(name, error);
      const route = runtimeRoute(observation);
      if (route !== "chat") {
        throw sendTargetUnavailable(`${INVALID_STRUCTURED_PROJECTION} Backend ${currentBackend.profile.id} runs ${name} ` +
          (route === "terminal" ? "in a terminal, not a chat. Nothing was sent."
            : `in no chat (${runtimeStateLabel(observation)}). Nothing was sent. ${FIND_LIVE}`));
      }
      const found = inputTarget({ agentId: listed.id, name: agentDisplayName(listed), project: listed.project,
        observation }, currentBackend);
      return { agent: { ...listed, chat: true, ...(found.dormant ? { dormant: found.dormant } : {}) } };
    }, { backend, pickBackend, onBackend, pause });
  } catch (error) {
    if (error instanceof SendFailure) return { refusal: error };
    throw error;
  }
}

/** What the backend said of a listed terminal Agent whose registered Session
 * took no input, when it named no other Session to send to (`lookup`, from
 * currentAgentSessionSuccessor), by the same route reading as an unlisted
 * target (runtimeRoute): `{ code, message, cause? }` when it could not be read
 * (`cause`, its failure), runs the Agent in a chat now or once woken (how to
 * reach that conversation), or has its terminal dormant or changing (what to
 * do); null when it confirms that no Session of the Agent takes input, so the
 * registration's own refusal stands. */
export function registrationStateNow(agentId, lookup) {
  if (lookup?.error) {
    return { code: "dure_send_target_unreadable", cause: lookup.error, message: "Dure could not ask its backend " +
      `where it runs now (${lookup.error.code ?? "request_failed"}). Send again once the backend answers.` };
  }
  const observation = lookup?.observation;
  const route = runtimeRoute(observation);
  const backend = { profile: { id: lookup?.backendProfileId } };
  if (route === "chat") {
    // A send that names the backend reads its records, not the app's list.
    return { code: "dure_send_target_unavailable", message: "Its backend runs it in a chat now, which the app's " +
      "list does not show yet. " + (isDureBackendProfileIdV1(backend.profile.id)
      ? `Send to that conversation with ${commandOn(["send", agentId], backend)}.`
      : "Send again once the list shows it.") };
  }
  if (route !== "terminal" || observation.state !== "transitioning") return null;
  return { code: "dure_send_target_unavailable",
    message: `Its backend has it ${runtimeStateLabel(observation)}. ${nextStep(agentId, observation, backend)}` };
}

/** Wakes a dormant Chat agent through its backend's runtime wake, so that
 * its conversation takes input again: `{ woke: true }` when this wake resumed
 * it; `{ woke: false }` when the same Agent runs Chat again without this wake
 * confirming it (another sender woke it first, which refuses this wake, or
 * this wake's answer was lost); or `{ refusal }` when nothing may be sent,
 * with the backend's failure of the wake, if any, as its cause. It never
 * wakes twice. */
async function wakeForInput({ id, name, dormant }, { backend, requestBackend }) {
  let failure;
  try {
    await wakeAgentRuntime({ agentId: id, ...dormant, backend, requestBackend });
    return { woke: true };
  } catch (error) {
    failure = error;
  }
  const { observation } = await inspectAgentRuntime({ backend, requestBackend }, id);
  if (agentRuntimeChatBinding(observation)) return { woke: false };
  // Only the backend's own answer says it did not wake the agent: a refusal,
  // or a runtime that is not running yet. A wake whose answer was lost may
  // still finish.
  const incomplete = failure instanceof ManagedRuntimeRecoveryIncompleteError;
  if (!incomplete && failure?.code !== "backend_transport_remote_error") {
    return { refusal: sendTargetUnavailable(`Dure could not confirm whether the backend woke ${name} ` +
      `(${failure?.code ?? "request_failed"}). Nothing was sent. Check it with ` +
      `${commandOn(["runtime", "get", id], backend)}, then send again.`, { cause: failure }) };
  }
  const why = incomplete ? runtimeStateLabel(failure.observation) : refusalLabel(failure);
  return { refusal: sendTargetUnavailable(`${name} was not running, and its backend did not wake it (${why}). ` +
    `Nothing was sent. ${nextStep(id, observation, backend)}`, { cause: failure }) };
}

/** Refusals of a wake for a message that leave it to the person: the backend is
 * too old for one, or no message can reach the agent's provider as it starts. */
const wakesForNoMessage = (failure) =>
  CAPABILITY_MISSING.has(failure?.code) || failure?.remoteCode === "agent_runtime_wake_not_by_message";

/** Answers of a backend that may have given the message: it ran out of time,
 * its worker broke off, or it gave the message and could not say how the agent
 * runs. Its other refusals of a wake come before the message is given. */
const MAY_HAVE_GIVEN = new Set(["backend_request_deadline_exceeded", "backend_request_worker_failed",
  "agent_runtime_wake_response_invalid", "agent_runtime_wake_outcome_unknown"]);

/** Sends `text` to a terminal Agent that rests (`agent.dormant`), which its
 * backend wakes for it, once however many send at the same time. The backend
 * gives it the message, or, for one its sender follows (`track`, which opens
 * it in the Session it is given), only wakes it. Resolves to the input for the
 * receipt, or to null when no message wakes this agent and nothing was sent.
 * Rejects with what else kept the message from it: the agent's usage limit,
 * a start that failed, or an answer that was lost. */
export async function sendToRestingAgent(agent, { title, text, track, followPrompt }, {
  backend, requestBackend = performBackendProfileRequest,
}) {
  const name = qualifiedAgentName(agent);
  let session, awake;
  const asking = askingFirstPrompt(requestBackend);
  let failure = { code: "runtime_response_invalid" };
  try {
    awake = await wakeAgentRuntime({ agentId: agent.id, ...agent.dormant,
      message: track ? { kind: "follows" } : { kind: "given", title, text }, backend,
      requestBackend: track && !followPrompt ? requestBackend : asking.requestBackend });
    session = agentRuntimeTerminalSession(awake);
  } catch (error) {
    // The inbox check refused before waking it or giving it any text.
    if (track && followPrompt && supportsFirstPrompt(backend.profile) && error.remoteCode === "agent_runtime_wake_first_prompt_only") {
      if (await recordedSendDelivery({ agentIds: [agent.id], backend, requestBackend }) === "inbox") {
        throw sendTargetUnavailable(`${name} needs an inbox to take this message. Nothing was sent.`);
      }
      return sendToRestingAgent(agent, { title, text, followPrompt }, { backend, requestBackend });
    }
    failure = error;
  }
  let firstPrompt = asking.answer();
  if (session && !track && followPrompt && !firstPrompt) {
    throw sendTargetUnavailable(`The backend woke ${name} but did not report delivery. Check the terminal before sending again.`,
      { deliveryState: OUTCOME_UNKNOWN });
  }
  if (session && !track && firstPrompt) {
    const { sessionId, workspaceId } = session;
    const epoch = awake.receipt.authority.authority.terminalEpoch;
    const backendId = backend.profile.id;
    const args = [sessionId, "--workspace", workspaceId, "--first-prompt", epoch, "--backend", backendId];
    let exitCode = firstPrompt.state === "let_go" ? 1 : firstPrompt.state === "unknown" ? 2 : 0;
    if (followPrompt && firstPrompt.state === "held") {
      const { collectWait, parseWaitArguments } = await import("./wait-command.mjs");
      const end = await collectWait(parseWaitArguments(args), { backend, requestBackend });
      firstPrompt = end.firstPrompt ?? firstPrompt;
      exitCode = end.exitCode;
    }
    const message = firstPromptLines(firstPrompt, { name, selector: agent.id, backendId }).join("\n");
    const follow = firstPrompt.state === "held" ? dureCommandLine(["wait", ...args]) : undefined;
    return { ...session, receipt: { kind: "resting_agent", delivery: "sent" }, firstPrompt, exitCode,
      diagnostic: { message, follow } };
  }
  if (session) return track ? track(session) : { ...session, receipt: { kind: "resting_agent", delivery: "sent" } };
  if (wakesForNoMessage(failure)) return null;
  if (failure?.remoteCode === "agent_runtime_wake_at_limit") {
    throw sendTargetUnavailable(`${name} rests, and its account is at its usage limit until ` +
      `${limitResetTime(failure.limitResetsAtMs)}. Nothing was sent. Send again then, or wake it now: ` +
      `${commandOn(runtimeWakeArgs(agent.id, agent.dormant), backend)}`, { cause: failure });
  }
  // Only the backend's refusal says that the message went nowhere. One that ran
  // out of time may still give it, and an answer without a refusal gave it,
  // though the agent no longer runs, as one that ended right after its start.
  const incomplete = failure instanceof ManagedRuntimeRecoveryIncompleteError;
  const why = incomplete ? runtimeStateLabel(failure.observation) : refusalLabel(failure ?? { code: "request_failed" });
  if (incomplete ? !track : failure?.code !== "backend_transport_remote_error" ||
      MAY_HAVE_GIVEN.has(failure.remoteCode)) {
    throw new SendFailure("dure_send_target_unavailable", `Dure could not confirm whether the backend woke ${name} ` +
      `(${why}). ` + (track ? "Nothing was sent. " : "It may have the message. ") +
      `Check it with ${commandOn(["runtime", "get", agent.id], backend)}` +
      (track ? ", then send again." : " and dure read before you send again."),
    { cause: failure, ...(track ? {} : { deliveryState: OUTCOME_UNKNOWN }) });
  }
  if (failure.remoteCode === "agent_runtime_wake_without_inbox") {
    throw sendTargetUnavailable(`${name} rests, and it has no inbox for a message to follow. Nothing was sent. ` +
      "Send without --track, which wakes it.", { cause: failure });
  }
  const { observation } = await inspectAgentRuntime({ backend, requestBackend }, agent.id);
  throw sendTargetUnavailable(agentRuntimeTerminalSession(observation)
    ? `${name} runs now, but did not take the message (${why}). Nothing was sent. Send it again.`
    : `${name} was resting, and its backend did not wake it (${why}). Nothing was sent. ` +
      nextStep(agent.id, observation, backend), { cause: failure });
}

/** Why a dormant Chat agent would not run the provider command `text` once
 * woken, or undefined when it would, or when its conversation can't be read:
 * the send then reads it after the wake (sendChatInput). */
async function dormantCommandRefusal(agentId, text, scope) {
  if (!providerCommandName(text)) return undefined;
  const conversation = await inspectConversation(conversationRequest(scope), agentId).catch(() => undefined);
  return conversation && chatCommandRefusal(text, conversation);
}

/** How long a receipt waits, in all, to learn what its message waits for. */
const QUEUE_WAIT_READ_MS = 5_000;

/** What the message `input` waits on when its backend queued it because the
 * agent's provider isn't running: the notice `dure wait --message` gives for
 * it (chat-queue-wait.mjs). The message is queued either way: a read that
 * fails, or that outlasts `signal`, says nothing and never holds the receipt. */
async function queueWaitOf({ agentId, sessionId: interactionSessionId }, { backend, requestBackend }, listSessions, signal) {
  const wait = await readQueueWait({ agentId, interactionSessionId }, { backend, requestBackend, listSessions, signal });
  return queueWaitNotice(wait, { agentId, backendId: backend.profile.id });
}

/** The send already succeeded. A failed inspection can't undo it, and a
 * provider may hold even a message delivered straight into a turn. */
async function chatDiagnostic(input, scope, listSessions) {
  const { agentId, providerGone, dispatched, receipt } = input;
  const signal = AbortSignal.timeout(QUEUE_WAIT_READ_MS);
  const wait = providerGone ? await queueWaitOf(input, scope, listSessions, signal) : undefined;
  if (!wait && supportsInputWait(scope.backend)) {
    const call = conversationRequest({ ...scope, signal });
    const inspected = await inspectChatInput(call, scope.backend, input.sessionId, receipt.inputId).catch(() => undefined);
    if (inspected?.wait) receipt.wait = inspected.wait;
  }
  if (receipt.delivery !== "queued" && !receipt.wait) return undefined;
  return queuedReceiptNotice({
    agentId, providerGone, dispatched, wait, inputWait: receipt.wait,
    follow: receipt.receiptPath
      ? dureCommandLine(["wait", "--message", receipt.receiptPath, "--json"])
      : commandOn(["transcript", agentId], scope.backend),
  });
}

/** A Chat agent's receipt, or the refusal that sent nothing or left the
 * outcome unknown. A tracked message (`opts.track`) keeps its tracking file.
 * One the app lists takes it only in the conversation the list shows. One
 * its backend found dormant is woken first, tracked or not; the receipt says
 * so when this send's wake resumed it. A queued message says what it waits
 * for and how to follow it (#4189), and names a wait that only a person ends
 * (#2954). */
async function sendToChatAgent(agent, text, opts, { environment, listSessions, ...scope }) {
  for (const [used, flag, reason] of [
    [!opts.enter, "--no-enter", "edits a chat draft in the app"],
    [opts.windowLabel !== undefined, "--window-label", "selects an app window"],
  ]) {
    if (used) {
      return { refusal: invalidSendArguments(`${flag} ${reason}; ${agent.name} takes this message through its ` +
        "conversation on the backend. Nothing was sent.") };
    }
  }
  // The conversation the app's list names, whole or not, fences the send.
  const conversation = { agentId: agent.id, text,
    ...(personAtTerminal(environment) ? { inputOrigin: "person" } : {}),
    expectedInteractionSessionId: agent.interactionProfile?.interactionSessionId ?? undefined, ...scope };
  try {
    if (opts.idempotencyKey !== undefined) requireChatInputKey(opts.idempotencyKey);
    requireSendBackend(scope.backend);
    const refusal = agent.dormant ? await dormantCommandRefusal(agent.id, text, scope) : undefined;
    if (refusal) return { refusal };
    const wake = agent.dormant ? await wakeForInput(agent, scope) : {};
    if (wake.refusal) return { refusal: wake.refusal };
    const input = opts.track
      ? await sendTrackedChatInput({ ...conversation, environment })
      : await sendChatInput({ ...conversation, idempotencyKey: opts.idempotencyKey });
    const diagnostic = await chatDiagnostic(input, scope, listSessions);
    const receipt = wake.woke ? { ...input.receipt, woke: true } : input.receipt;
    return { agent, input: { ...input, receipt, ...(diagnostic ? { diagnostic } : {}) } };
  } catch (error) {
    if (error instanceof SendFailure) return { refusal: error };
    throw error;
  }
}

/**
 * Sends `text` to what findUnlistedTarget found, or a submitted message to a
 * Chat agent the app lists: `{ agent, input }` for the receipt, or
 * `{ refusal }` when a Chat agent's message was not sent or its outcome is
 * unknown. Terminal input goes through `sendExactSession`, which reports its
 * own failures. `listSessions` reads the backend's listing of its Sessions for
 * what a queued Chat message waits on (readQueueWait).
 */
export async function sendThroughBackend(agent, text, opts, {
  backend, requestBackend = performBackendProfileRequest, sendExactSession, environment = process.env, listSessions,
}) {
  if (typeof agent === "string") return { agent: { name: agent }, input: await sendExactSession(agent, text, opts) };
  if (agent.chat) return sendToChatAgent(agent, text, opts, { backend, requestBackend, environment, listSessions });
  const { sessionId, workspaceId } = agent.runtimeBinding;
  return { agent, input: await sendExactSession(sessionId, text, { ...opts, workspace: workspaceId }) };
}
