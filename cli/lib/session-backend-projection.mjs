// The Agents a backend binds to a listed Session that the app names none for.
// A Run started without a window that no app registered, or an Agent the app
// lost, still runs in its Session: the backend's binding is the runtime
// authority and its Run record names the Agent, so `dure ls` names the Agent
// and its account from there instead of listing a Session that looks orphaned
// (#1295). Reading never starts, stops or resends anything.
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { inspectAgentRuntime, listRunRecords, sessionAgentIds } from "./run-agent-selection.mjs";
import { bindingProjection } from "./session-naming.mjs";
import {
  SESSION_QUERY_SCHEMA_VERSION, accountReference, projectSession, projectedGeneration, sameGeneration,
} from "./session-runtime-projection.mjs";

/** Whether `backend` is asked for this row's Agents: a live Session the app's
 * Agent list names none for, on a backend this machine reaches without a
 * network. The lookup costs requests per row, and over SSH each request
 * starts its own ssh process, so a remote listing keeps its single request
 * and `dure runs show <session-id>` names a row's Agent there. */
export function asksBackendForAgents(backend, session) {
  return backend?.profile?.transport?.kind === "local" && !backend.error &&
    session.liveness.state === "alive" && session.clientProjection.agents.length === 0;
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
  const runtimeGeneration = projectedGeneration(session.runtime?.generation);
  return bindingProjection(bound.filter(Boolean), {
    exactRuntimeGeneration: session.liveness.exactGeneration && runtimeGeneration !== null,
    exact: (entry) => entry.generation !== null && sameGeneration(entry.generation, runtimeGeneration),
    project: (entry) => entry.agent,
  });
}

/** Whether `backend` is asked for the Chat runtime of a row it listed without
 * one: a live Session on this machine that neither the app nor a terminal
 * binding names an Agent for, where a Chat runtime's provider may run. A
 * listing through the backend already carries it. */
export function asksBackendForChatRuntime(backend, session) {
  return !session.chatRuntime && asksBackendForAgents(backend, session) &&
    session.backendProjection?.agents.length === 0;
}

/** The Chat runtime that runs in `session`, as the backend's own `sessions.show`
 * of the same live generation reports it, or null when none runs there or the
 * backend cannot say. */
export async function readChatRuntime(backend, session, {
  requestBackend = performBackendProfileRequest,
  deadlineMs,
  signal,
} = {}) {
  try {
    const response = await requestBackend(backend.profile, {
      operation: "sessions.show",
      requiredCapabilities: ["sessions.show"],
      body: { schemaVersion: SESSION_QUERY_SCHEMA_VERSION, sessionId: session.sessionId, workspaceId: session.workspaceId },
    }, { ...backend.transportOptions, deadlineMs, ...(signal ? { signal } : {}) });
    const shown = projectSession(response?.result?.session, Date.now());
    return shown?.sessionId === session.sessionId && shown.workspaceId === session.workspaceId &&
      sameGeneration(shown.runtime.generation, session.runtime.generation)
      ? shown.chatRuntime
      : null;
  } catch {
    return null;
  }
}
