// The Agent this process runs for, and the name it goes by: the one answer
// behind `dure whoami` and the sender a `dure send` header names.
import { recordedLocalBackend, requestWithin } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { identifyCaller } from "./client-introduction.mjs";
import { agentsInSession } from "./client-registry.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { readAgentNames } from "./listed-agent-names.mjs";
import { CLIENT_LINK_CAPABILITY } from "./profile-messages-command.mjs";
import { callerRun, sessionAgentIds } from "./run-agent-selection.mjs";

/** How long each backend read that names the caller may take. */
const LOOKUP_DEADLINE_MS = 2500;

// The backend can resolve a Session even after a move. A rejected claim
// (null) must never be revived from a stale list or the other environment ID.
async function confirmedCaller(claim, backend, requestBackend) {
  if (!claim || !backend?.profile?.expected?.capabilities?.includes(CLIENT_LINK_CAPABILITY)) return undefined;
  const client = await identifyCaller({ caller: claim }, {
    backend: async () => backend, request: requestWithin({ deadlineMs: LOOKUP_DEADLINE_MS }, requestBackend),
  });
  if (client && claim.agentId && client.agentId !== claim.agentId) return null;
  return client;
}

/** The Agents of the app's list this process may run for: the one a Chat
 * agent's tool shell names, or those in the Session it runs in. */
function listedCallers(registry, claim, sessionId) {
  if (!claim?.agentId) return agentsInSession(registry, sessionId);
  return Array.isArray(registry?.agents) ? registry.agents.filter((agent) => agent.id === claim.agentId) : [];
}

/** An Agent as its Run record names it, in the shape of the app's list with
 * only what that record says. `session` is the one it was found by, if any. */
const recordedAgent = (run, session) => ({
  id: run.agentId,
  name: run.name,
  ...(run.givenName === undefined ? {} : { displayName: run.givenName }),
  provider: run.providerId,
  sessionId: session?.sessionId,
});

/** Applies the name the local backend keeps for each listed caller Agent, if
 * that backend is already running and answers within LOOKUP_DEADLINE_MS. */
async function withCallerKeptNames(agents, backend, requestBackend) {
  const ids = agents.map((agent) => agent?.id).filter(Boolean);
  if (ids.length === 0 || !backend) return agents;
  const kept = await readAgentNames(backend, ids, { requestBackend, deadlineMs: LOOKUP_DEADLINE_MS });
  if (!kept?.names.size) return agents;
  return agents.map((agent) => (kept.names.has(agent.id) ? { ...agent, displayName: kept.names.get(agent.id) } : agent));
}

/** The Agent this process runs for, as its environment claims it (callerClaim)
 * and the app's list names it. One the list does not hold is named by the Run
 * that started it, which this computer's own backend records: the CLI runs
 * where its caller runs. That backend is never started to ask it. An Agent ID
 * nothing knows is never answered by the Agent of the Session. It is not an
 * authenticated identity.
 *
 * `{ source, agents }`: `source` says what claimed it, `caller_agent` (a Chat
 * agent's tool shell) or `session`, and is null outside an Agent, where
 * nothing is read. `agents` holds the one Agent, none, or every Agent the list
 * has in that Session. With none, `unread` is the code of the failure that
 * kept the backend from saying. */
export async function callerAgent({ loadRegistry, environment = process.env,
  callerBackend = recordedLocalBackend, requestBackend = performBackendProfileRequest }) {
  const claim = callerClaim(environment);
  const sessionId = environment.HMUX_SESSION_ID;
  if (!claim && !sessionId) return { source: null, agents: [] };
  const source = claim?.agentId ? "caller_agent" : "session";
  const registry = loadRegistry();
  const backend = await callerBackend().catch(() => null);
  const client = await confirmedCaller(claim, backend, requestBackend);
  if (client === null) return { source, agents: [] };
  const listed = listedCallers(registry, client ?? claim, sessionId);
  if (listed.length) return { source, agents: await withCallerKeptNames(listed, backend, requestBackend) };
  if (!claim || !backend) return { source, agents: [] };
  const bounded = { ...backend, transportOptions: { ...backend.transportOptions, deadlineMs: LOOKUP_DEADLINE_MS } };
  try {
    const run = await callerRun({ environment, backend: bounded, requestBackend, callerId: client?.agentId });
    return { source, agents: run ? [recordedAgent(run, claim.session)] : [] };
  } catch (error) {
    if (typeof error?.code !== "string") throw error;
    return { source, agents: [], unread: error.code };
  }
}

/** A possible agent can safely keep a Run headless. Suppressing a person's
 * first note needs positive evidence beyond an inherited Chat ID. */
export async function isCallerAgent({
  loadRegistry,
  environment = process.env,
  callerBackend = recordedLocalBackend,
  requestBackend,
  forStart = false,
  askedForClient = false,
} = {}) {
  const claim = callerClaim(environment);
  if (!claim) return false;
  const backend = await callerBackend().catch(() => null);
  if (!askedForClient) {
    const client = await confirmedCaller(claim, backend, requestBackend);
    if (client !== undefined) return Boolean(client);
  }
  const request = requestWithin({ deadlineMs: LOOKUP_DEADLINE_MS }, requestBackend);
  const capabilities = backend?.profile?.expected?.capabilities ?? [];
  if (claim.agentId) {
    if (!capabilities.includes("agent_spawn.list")) return !forStart;
    try {
      return Boolean(await callerRun({ environment, backend, requestBackend: request }));
    } catch (error) {
      if (!error?.code) throw error;
      return !forStart;
    }
  }
  if (backend && !capabilities.includes(CLIENT_LINK_CAPABILITY)) {
    const owners = await sessionAgentIds({ ...claim.session, backend, requestBackend: request }).catch(() => null);
    if (owners) return owners.length === 1;
  }
  const registry = loadRegistry();
  if (!forStart && agentsInSession(registry, claim.session.sessionId).length) return true;
  return registry?.agents?.filter(({ runtimeBinding: binding }) => binding?.source === "local" &&
    binding.sessionId === claim.session.sessionId && binding.workspaceId === claim.session.workspaceId).length === 1;
}
