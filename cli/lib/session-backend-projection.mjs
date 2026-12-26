// The Agents a backend binds to a listed Session that the app names none for.
// A Run started without a window that no app registered, or an Agent the app
// lost, still runs in its Session: the backend's binding is the runtime
// authority and its Run record names the Agent, so `dure ls` names the Agent
// and its account from there instead of listing a Session that looks orphaned
// (#1295). Reading never starts, stops or resends anything.
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { inspectAgentRuntime, listRunRecords, sessionAgentIds } from "./run-agent-selection.mjs";
import { bindingProjection } from "./session-naming.mjs";
import { accountReference, projectedGeneration, sameGeneration } from "./session-runtime-projection.mjs";
import { boundedText, record } from "./contracts/wire-validation.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";

const LIST_OPERATION = "agent_runtime.native_session.list";
/** A backend with this answers for all the rows of a listing at once (#4264). */
export const NATIVE_SESSION_LIST_CAPABILITY = "agent_runtime.native_session.list.v1";
/** The most Sessions a backend takes in one request. */
const MAX_LISTED_SESSIONS = 256;
/** What a full request can answer; the default is for one Agent's facts. */
const MAX_LIST_RESPONSE_BYTES = 2 * 1024 * 1024;

/** Whether `backend` is asked for this row's Agents: a live Session the app's
 * Agent list names none for and no Chat runtime runs in, on a backend this
 * machine reaches without a network. A backend that predates the list costs
 * requests per row, and over SSH each request starts its own ssh process, so
 * a remote listing keeps its single request and `dure runs show <session-id>`
 * names a row's Agent there. */
export function asksBackendForAgents(backend, session) {
  return backend?.profile?.transport?.kind === "local" && !backend.error &&
    session.liveness.state === "alive" &&
    session.provider?.id !== "local-shell" &&
    session.clientProjection.agents.length === 0 &&
    !session.chatRuntime;
}

async function runName(scope, agentId) {
  try {
    const { page } = await listRunRecords({ ...scope, selector: agentId });
    return page?.runs.find((run) => run.agentId === agentId)?.name ?? null;
  } catch {
    // An Agent the app launched has no Run record; its ID names it.
    return null;
  }
}

/** One Agent the backend binds to `session`: null when its current runtime
 * is another Session, undefined when the backend cannot say. */
async function boundAgent(scope, session, agentId) {
  const [{ observation }, name] = await Promise.all([
    inspectAgentRuntime(scope, agentId),
    runName(scope, agentId),
  ]);
  if (!observation) return undefined;
  const runtime = observation.state === "stable" ? observation.receipt.authority?.authority : undefined;
  if (runtime?.binding?.sessionId !== session.sessionId ||
      runtime.runtimeWorkspaceId !== session.workspaceId) return null;
  return {
    agent: {
      id: agentId,
      name,
      accountReference: accountReference(observation.receipt.executionProfile, runtime.binding.credentialReferenceId),
    },
    generation: projectedGeneration(runtime),
  };
}

/** The Agents bound to `session`, as `{agent, generation}`, projected onto its row. */
function projectBound(session, bound) {
  const runtimeGeneration = projectedGeneration(session.runtime?.generation);
  return bindingProjection(bound, {
    exactRuntimeGeneration: session.liveness.exactGeneration && runtimeGeneration !== null,
    exact: (entry) => entry.generation !== null && sameGeneration(entry.generation, runtimeGeneration),
    project: (entry) => entry.agent,
  });
}

/** One listed Session's Agents, or null when an entry does not say whose it is. */
function parseListedAgents(entry) {
  if (!Array.isArray(entry.agents) || !entry.agents.every((agent) => isDureDomainIdV1(agent?.agentId))) return null;
  return entry.agents.map((agent) => ({
    workspaceId: agent.workspaceId,
    agent: {
      id: agent.agentId,
      name: boundedText(agent.name, 1024) ? agent.name : null,
      accountReference: accountReference(agent.executionProfile, agent.credentialReferenceId),
    },
    generation: projectedGeneration(agent.generation),
  }));
}

/** The backend's projection of each of `sessions`, in their order, each as
 * readBackendProjection gives it, from one request for all of them. Undefined
 * for a backend that predates the list. */
export async function listBackendProjections(backend, sessions, {
  requestBackend = performBackendProfileRequest,
  deadlineMs,
  signal,
} = {}) {
  if (!backend.profile.expected?.capabilities?.includes(NATIVE_SESSION_LIST_CAPABILITY)) return undefined;
  const sessionIds = [...new Set(sessions.map((session) => session.sessionId))];
  const listed = new Map();
  try {
    for (let start = 0; start < sessionIds.length; start += MAX_LISTED_SESSIONS) {
      const response = await requestBackend(backend.profile, {
        operation: LIST_OPERATION, requiredCapabilities: [NATIVE_SESSION_LIST_CAPABILITY],
        body: { schemaVersion: 1, sessionIds: sessionIds.slice(start, start + MAX_LISTED_SESSIONS) },
      }, {
        ...backend.transportOptions,
        maxResponseBytes: MAX_LIST_RESPONSE_BYTES,
        ...(deadlineMs === undefined ? {} : { deadlineMs }),
        ...(signal ? { signal } : {}),
      });
      for (const entry of response.result.sessions) {
        if (record(entry)) listed.set(entry.sessionId, parseListedAgents(entry));
      }
    }
  } catch (error) {
    // A backend started before this read is asked row by row.
    if (error?.code === "backend_transport_capability_missing") return undefined;
  }
  return sessions.map((session) => {
    const agents = listed.get(session.sessionId);
    return agents ? projectBound(session, agents.filter(({ workspaceId }) => workspaceId === session.workspaceId)) : null;
  });
}

/** The backend's projection of one Session's Agents, shaped like the app's,
 * or null when the backend cannot say. */
export async function readBackendProjection(backend, session, {
  requestBackend = performBackendProfileRequest,
  deadlineMs,
  signal,
} = {}) {
  const scope = {
    backend: {
      profile: backend.profile,
      transportOptions: { ...backend.transportOptions, deadlineMs, ...(signal ? { signal } : {}) },
    },
    requestBackend,
    deadlineMs,
  };
  let agentIds;
  try {
    agentIds = await sessionAgentIds({ ...scope, sessionId: session.sessionId });
  } catch {
    return null;
  }
  if (agentIds === null) return null;
  const bound = await Promise.all(agentIds.map((agentId) => boundAgent(scope, session, agentId)));
  if (bound.includes(undefined)) return null;
  return projectBound(session, bound.filter(Boolean));
}
