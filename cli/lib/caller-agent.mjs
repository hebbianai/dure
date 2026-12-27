// The Agent this process runs for, and the name it goes by: the one answer
// behind `dure whoami` and the sender a `dure send` header names.
import { recordedLocalBackend } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentsInSession } from "./client-registry.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { readAgentNames } from "./listed-agent-names.mjs";
import { callerRun } from "./run-agent-selection.mjs";

/** How long each backend read that names the caller may take. */
const LOOKUP_DEADLINE_MS = 2500;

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
async function withCallerKeptNames(agents, { callerBackend, requestBackend }) {
  const ids = agents.map((agent) => agent?.id).filter(Boolean);
  if (ids.length === 0) return agents;
  const backend = await callerBackend().catch(() => null);
  if (!backend) return agents;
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
  const listed = listedCallers(loadRegistry(), claim, sessionId);
  if (listed.length) return { source, agents: await withCallerKeptNames(listed, { callerBackend, requestBackend }) };
  if (!claim) return { source, agents: listed };
  const backend = await callerBackend();
  if (!backend) return { source, agents: [] };
  const bounded = { ...backend, transportOptions: { ...backend.transportOptions, deadlineMs: LOOKUP_DEADLINE_MS } };
  try {
    const run = await callerRun({ environment, backend: bounded, requestBackend });
    return { source, agents: run ? [recordedAgent(run, claim.session)] : [] };
  } catch (error) {
    if (typeof error?.code !== "string") throw error;
    return { source, agents: [], unread: error.code };
  }
}

/** Whether this process runs inside an agent: a Chat agent's tool shell,
 * or a Session `callerAgent` finds an Agent in or can't say about. */
export async function isCallerAgent({
  loadRegistry,
  environment = process.env,
  callerBackend,
  requestBackend,
} = {}) {
  const claim = callerClaim(environment);
  if (!claim || claim.agentId) return Boolean(claim);
  const caller = await callerAgent({ loadRegistry, environment, callerBackend, requestBackend });
  return caller.agents.length > 0 || caller.unread !== undefined;
}
