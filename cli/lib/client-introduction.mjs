import { appBackendContext } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { CLIENT_OUTBOX_CAPABILITY } from "./client-outbox-send.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { validSpawnParentClient } from "./contracts/spawn-parent.mjs";
import { CLIENT_LINK_CAPABILITY } from "./profile-messages-command.mjs";

// An agent of this computer as the remote backends this computer uses know
// it (#1799): this computer's client ID there and the agent's own ID, as this
// computer's backend names them (`client_link.client`). An agent that started
// a Run on such a backend, or sent a message to one of its agents, is
// introduced to it (`client_link.introduce`), which a consent of the
// `introduced` scope (dure profiles messages) then opens up to messages from
// that backend's agents. A Run it starts there is recorded on this computer
// before it starts (`client_link.record_run`), so that its child's results
// reach that agent, from the first. Only this CLI introduces or records; a
// remote backend can't.

/** Whether `backend` is a remote backend whose agents may message this
 * computer's agents: one reached over SSH that keeps a client outbox. */
function keepsClientOutbox(backend) {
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
  return await identify({ caller });
}

/** This computer as remote backends know it and the calling agent, as this
 * computer's own backend names them: `{ clientId, agentId }`, or undefined
 * when it can't. Nothing is recorded. */
export async function identifyCaller({ caller }, local = {}) {
  return askLocalBackend("client_link.client", { schemaVersion: 1, agent: caller }, local);
}

/** Introduces an agent of this computer to the backend `profileId` reaches,
 * only once that backend took something of the agent's: a Run it started, or
 * a message. `{ clientId, agentId }`, or undefined when this computer's
 * backend can't. */
export async function introduceCaller({ profileId, caller }, local = {}) {
  return askLocalBackend("client_link.introduce", { schemaVersion: 1, profileId, agent: caller }, local);
}

/** Records a Run an agent of this computer is about to start on the backend
 * `profileId` reaches, as that backend planned it (`run`: its operation and
 * child Agent IDs), before it starts. It introduces nobody. `{ clientId,
 * agentId }`, or undefined when this computer's backend can't. */
export async function recordRunParent({ profileId, caller, run }, local = {}) {
  return askLocalBackend("client_link.record_run", { schemaVersion: 1, profileId, agent: caller, run }, local);
}

async function askLocalBackend(operation, body, { backend = appBackendContext, request = performBackendProfileRequest } = {}) {
  const local = await backend();
  if (local.error || !(local.profile?.expected?.capabilities ?? []).includes(CLIENT_LINK_CAPABILITY)) return undefined;
  try {
    const { result } = await request(local.profile, {
      operation,
      requiredCapabilities: [CLIENT_LINK_CAPABILITY],
      body,
    }, local.transportOptions);
    const client = { clientId: result?.clientId, agentId: result?.agentId };
    return validSpawnParentClient(client) ? client : undefined;
  } catch {
    return undefined;
  }
}
