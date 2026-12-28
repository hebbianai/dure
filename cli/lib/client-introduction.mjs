import { appBackendContext } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import {
  CLIENT_OUTBOX_CAPABILITY, CLIENT_OUTBOX_RECIPIENT_BEGINNING_CAPABILITY, toClientAnswerLine,
} from "./client-outbox-send.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { validSpawnParentClient } from "./contracts/spawn-parent.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { CLIENT_LINK_CAPABILITY, messagesOn } from "./profile-messages-command.mjs";

// An agent of this computer as the remote backends this computer uses know
// it (#1799): this computer's client ID there and the agent's own ID, as this
// computer's backend names them (`client_link.client`). An agent that started
// a Run on such a backend, or sent a message to one of its agents, is
// introduced to it (`client_link.introduce`), which a consent of the
// `introduced` scope (dure profiles messages) then opens up to messages from
// that backend's agents. A Run it starts there is recorded on this computer
// before it starts (`client_link.record_run`), so that its child's results
// reach that agent, from the first. Only this CLI introduces or records; a
// remote backend can't. A message it sends there ends with the send that
// answers it from there, unless this computer takes no messages from there
// (answerRoute).

/** Whether `backend` is a remote backend whose agents may message this
 * computer's agents: one reached over SSH that keeps a client outbox. */
export function keepsClientOutbox(backend) {
  return backend?.profile?.transport?.kind === "ssh" &&
    (backend.profile.expected?.capabilities ?? []).includes(CLIENT_OUTBOX_CAPABILITY);
}

/** The agent this process runs in, as `backend` knows it, when that is a
 * remote backend that keeps a client outbox: `{ clientId, agentId }`, or
 * undefined outside an agent or when this computer's backend can't name it.
 * Nothing is recorded. */
export async function callerAsClient(backend, { environment = process.env, identify = identifyCaller } = {}) {
  const caller = callerClaim(environment);
  if (!caller || !keepsClientOutbox(backend)) return undefined;
  return (await identify({ caller })) ?? undefined;
}

/** This computer as remote backends know it and the calling agent, as this
 * computer's own backend names them: `{ clientId, agentId }`, null when the
 * backend rejects the claim, or undefined when unavailable. Nothing is recorded. */
export async function identifyCaller({ caller }, local = {}) {
  const result = await askLocalBackend("client_link.client", { schemaVersion: 1, agent: caller }, local);
  return result === null ? null : asClient(result);
}

/** Whether this computer's backend lets agents on the backend `profileId`
 * reaches message this computer's agents now (dure profiles messages):
 * true or false, or undefined when it can't say. */
export async function messagesFromBackend(profileId, local = {}) {
  const result = await askLocalBackend("client_link.consents", { schemaVersion: 1 }, local);
  return Array.isArray(result?.consents) ? messagesOn(profileId, result.consents) : undefined;
}

export function enableMessagesCommand(profileId) {
  return dureCommandLine(["profiles", "messages", profileId, "on"]);
}

/** Whether the backend `profile` reaches finds a recipient by the beginning
 * of its Agent ID (#2924). */
const readsBeginnings = (profile) =>
  (profile?.expected?.capabilities ?? []).includes(CLIENT_OUTBOX_RECIPIENT_BEGINNING_CAPABILITY);

/** How an agent on `backend` answers `client`, the agent of this computer
 * that sends to it (callerAsClient): `{ line }`, the line the message ends
 * with, or `{ unsaid }`, what the sender is told instead when this
 * computer's backend says that no message from there reaches its agents
 * now, so that no line points at a send that can't arrive. When it can't
 * say, the line stays. Without a client, nothing. The line is short only
 * when both sides read the beginning of an Agent ID (#2924): `backend`'s
 * dure, as its profile expects it, and this computer's backend as it serves
 * this CLI now (`ownBackend`), which until an app update activates it may be
 * the release before this CLI's (#2671). */
export async function answerRoute(backend, client, {
  messagesFrom = messagesFromBackend, ownBackend = appBackendContext,
} = {}) {
  if (!client) return {};
  const profileId = backend.profile.id;
  const [messages, short] = await Promise.all([messagesFrom(profileId),
    readsBeginnings(backend.profile) && ownBackend().then((local) => !local.error && readsBeginnings(local.profile))]);
  if (messages === false) {
    return { unsaid: `The message doesn't say how to answer it: messages from agents on ${profileId} are off on ` +
      `this computer, so answers can't reach ${client.agentId} until the person here runs ` +
      `${enableMessagesCommand(profileId)}.` };
  }
  const line = toClientAnswerLine(client, { short });
  return line ? { line } : {};
}

/** Introduces an agent of this computer to the backend `profileId` reaches,
 * only once that backend took something of the agent's: a Run it started, or
 * a message. `{ clientId, agentId }`, or undefined when this computer's
 * backend can't. */
export async function introduceCaller({ profileId, caller }, local = {}) {
  return asClient(await askLocalBackend("client_link.introduce", { schemaVersion: 1, profileId, agent: caller }, local));
}

/** Records a Run an agent of this computer is about to start on the backend
 * `profileId` reaches, as that backend planned it (`run`: its operation and
 * child Agent IDs), before it starts. It introduces nobody. `{ clientId,
 * agentId }`, or undefined when this computer's backend can't. */
export async function recordRunParent({ profileId, caller, run }, local = {}) {
  return asClient(await askLocalBackend("client_link.record_run", { schemaVersion: 1, profileId, agent: caller, run }, local));
}

/** What this computer's backend answers `operation`, or undefined when it
 * can't. */
async function askLocalBackend(operation, body, { backend = appBackendContext, request = performBackendProfileRequest } = {}) {
  const local = await backend();
  if (local.error || !(local.profile?.expected?.capabilities ?? []).includes(CLIENT_LINK_CAPABILITY)) return undefined;
  try {
    const { result } = await request(local.profile, {
      operation,
      requiredCapabilities: [CLIENT_LINK_CAPABILITY],
      body,
    }, local.transportOptions);
    return result;
  } catch (error) {
    if (operation === "client_link.client" && error?.details?.code === "client_link_agent_unknown") return null;
    return undefined;
  }
}

/** The computer and agent `result` names, or undefined when it names no
 * valid pair. */
function asClient(result) {
  const client = { clientId: result?.clientId, agentId: result?.agentId };
  return validSpawnParentClient(client) ? client : undefined;
}
