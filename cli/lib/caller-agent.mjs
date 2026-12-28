// The Agent this process runs for, and the name it goes by: the one answer
// behind `dure whoami` and the sender a `dure send` header names.
import { appBackendContext, recordedLocalBackend } from "./backend-query-context.mjs";
import { BACKEND_WORKFLOW_DEADLINE_MS, BackendTransportError, performBackendProfileRequest } from "./backend-transport.mjs";
import { identifyCaller } from "./client-introduction.mjs";
import { agentsInSession } from "./client-registry.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { readAgentNames } from "./listed-agent-names.mjs";
import { CLIENT_LINK_CAPABILITY } from "./profile-messages-command.mjs";
import { callerRun, sessionAgentIds } from "./run-agent-selection.mjs";

/** One budget for identifying the caller, including any fallback reads. */
const LOOKUP_DEADLINE_MS = 2500;

function callerBudget(until) {
  return async (read) => {
    const remaining = until - Date.now();
    const timeout = () => new BackendTransportError("backend_transport_timeout");
    if (!(remaining > 0)) throw timeout();
    let timer;
    try {
      return await Promise.race([read(remaining), new Promise((_, reject) => {
        timer = setTimeout(() => reject(timeout()), remaining);
      })]);
    } finally {
      clearTimeout(timer);
    }
  };
}

// A null client is a refusal. An unavailable read says nothing about the
// claim. A remote outbox can use the same answer as the sender or Run.
// Without that address a server's answers reach nobody (`asClient`), so it
// may wait for this computer's backend to start. A name isn't worth that.
async function lookupCaller(claim, { callerBackend, requestBackend = performBackendProfileRequest, deadlineMs, identify, asClient }) {
  const commandEnds = Date.now() + (deadlineMs ?? Infinity);
  const budget = (limit) => callerBudget(Math.min(commandEnds, Date.now() + limit));
  const requestWith = (within) => (profile, body, options) => within((remaining) =>
    requestBackend(profile, body, { ...options, deadlineMs: remaining }));
  const within = budget(asClient ? BACKEND_WORKFLOW_DEADLINE_MS : LOOKUP_DEADLINE_MS);
  const request = requestWith(within);
  const local = callerBackend ?? (claim && asClient && !identify ? appBackendContext : recordedLocalBackend);
  const backend = await within(() => local()).catch(() => null);
  let client;
  if (claim && asClient && identify) client = await within(() => identify({ caller: claim })).catch(() => undefined);
  else if (claim && backend?.profile?.expected?.capabilities?.includes(CLIENT_LINK_CAPABILITY)) {
    client = await identifyCaller({ caller: claim }, { backend: async () => backend, request });
  }
  if (client && claim.agentId && client.agentId !== claim.agentId) client = null;
  return { backend, request: asClient ? requestWith(budget(LOOKUP_DEADLINE_MS)) : request, client };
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
  const kept = await readAgentNames(backend, ids, { requestBackend });
  if (!kept?.names.size) return agents;
  return agents.map((agent) => (kept.names.has(agent.id) ? { ...agent, displayName: kept.names.get(agent.id) } : agent));
}

/** The Agent this process runs for, as its environment claims it (callerClaim)
 * and the app's list names it. One the list does not hold is named by the Run
 * that started it, which this computer's own backend records: the CLI runs
 * where its caller runs. With `asClient`, a remote send takes the one
 * confirmed client address instead of a display name. An Agent ID
 * nothing knows is never answered by the Agent of the Session. It is not an
 * authenticated identity.
 *
 * `{ source, agents }`: `source` says what claimed it, `caller_agent` (a Chat
 * agent's tool shell) or `session`, and is null outside an Agent, where
 * nothing is read. `agents` holds the one Agent, none, or every Agent the list
 * has in that Session. With none, `unread` is the code of the failure that
 * kept the backend from saying. */
export async function callerAgent({ loadRegistry, environment = process.env, ...scope }) {
  const claim = callerClaim(environment);
  const sessionId = environment.HMUX_SESSION_ID;
  if (!claim && !sessionId) return { source: null, agents: [] };
  const source = claim?.agentId ? "caller_agent" : "session";
  const { backend, request, client } = await lookupCaller(claim, scope);
  if (client && scope.asClient) return { source, agents: [], client };
  // A new terminal can appear in the app before adoption. A backend that
  // knows its owner (including after a move) takes priority over that list.
  if (client === null && claim?.agentId) return { source, agents: [] };
  const listed = listedCallers(loadRegistry(), client ?? claim, sessionId);
  if (listed.length) return { source, agents: await withCallerKeptNames(listed, backend, request) };
  if (client === null || !claim || !backend?.profile) return { source, agents: [] };
  try {
    const run = await callerRun({ environment, backend, requestBackend: request, callerId: client?.agentId });
    return { source, agents: run ? [recordedAgent(run, claim.session)] : [] };
  } catch (error) {
    if (typeof error?.code !== "string") throw error;
    return { source, agents: [], unread: error.code };
  }
}

/** Placement and parent resolution share this answer. An unverified Chat
 * claim can keep a Run headless and go to the local backend for resolution.
 * Suppressing the person's first note requires stronger evidence. */
export async function callerForRun({ loadRegistry, environment = process.env, ...scope }) {
  const claim = callerClaim(environment);
  if (!claim) return { agentCaller: false, confirmed: false };
  const { backend, request, client } = await lookupCaller(claim, scope);
  if (client) return { agentCaller: true, confirmed: true, client };
  const capabilities = backend?.profile?.expected?.capabilities ?? [];
  if (claim.agentId) {
    if (client === null) return { agentCaller: false, confirmed: false, rejected: true };
    // An Agent need not have a Run record, especially on an older backend.
    let confirmed = false;
    if (capabilities.includes("agent_spawn.list")) {
      try {
        confirmed = Boolean(await callerRun({ environment, backend, requestBackend: request }));
      } catch (error) {
        if (!error?.code) throw error;
      }
    }
    return { agentCaller: true, confirmed };
  }
  const registry = loadRegistry();
  const listed = agentsInSession(registry, claim.session.sessionId).length > 0;
  if (client === null) return { agentCaller: listed, confirmed: false };
  const bound = registry?.agents?.filter(({ runtimeBinding: binding }) => binding?.source === "local" &&
    binding.sessionId === claim.session.sessionId && binding.workspaceId === claim.session.workspaceId).length === 1;
  if (!backend?.profile) return { agentCaller: listed || bound, confirmed: bound };
  if (!capabilities.includes(CLIENT_LINK_CAPABILITY)) {
    try {
      const owners = await sessionAgentIds({ ...claim.session, backend, requestBackend: request });
      if (owners) return { agentCaller: listed || owners.length === 1, confirmed: owners.length === 1 };
      return { agentCaller: listed || bound, confirmed: bound };
    } catch (error) {
      if (!error?.code) throw error;
    }
  }
  // An unreadable Session must not grant a person's rename privilege.
  return { agentCaller: true, confirmed: bound };
}

/** A listed Session suffices when all we need is a conservative yes. */
export async function isCallerAgent(scope = {}) {
  const claim = callerClaim(scope.environment);
  if (!claim) return false;
  if (!scope.forStart && claim.session && agentsInSession(scope.loadRegistry(), claim.session.sessionId).length) return true;
  const caller = await callerForRun(scope);
  return scope.forStart ? caller.confirmed : caller.agentCaller;
}
