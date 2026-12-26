// The client side of a backend's `agent_runtime.resting.list`: every Agent
// that was stopped while it was idle, with its conversation kept, and since
// when (#3928). A Host shows only that such an Agent's provider exited.
// Reading the list never wakes one.
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { formatDuration } from "./hub-run-records.mjs";

const OPERATION = "agent_runtime.resting.list";
const CAPABILITY = "agent_runtime.resting.list.v1";

const named = (value) => typeof value === "string" && value.length > 0;

/** A backend's list, or null when any entry does not say who rests since when. */
function parseRestingAgents(value) {
  if (!Array.isArray(value)) return null;
  const resting = value.map((entry) => entry !== null && typeof entry === "object" &&
      isDureDomainIdV1(entry.agentId) && Number.isSafeInteger(entry.restingSinceMs) && entry.restingSinceMs >= 0
    ? { agentId: entry.agentId, name: named(entry.name) ? entry.name : null, sinceMs: entry.restingSinceMs,
      session: named(entry.session?.sessionId) && named(entry.session?.workspaceId)
        ? { sessionId: entry.session.sessionId, workspaceId: entry.session.workspaceId } : null }
    : null);
  return resting.includes(null) ? null : resting;
}

/** One backend's resting Agents, or null when it cannot say, as a backend
 * that predates the list. */
export async function readRestingAgents(backend, {
  requestBackend = performBackendProfileRequest,
  deadlineMs,
  signal,
} = {}) {
  const profile = backend?.profile;
  if (!profile || backend.error || !profile.expected?.capabilities?.includes(CAPABILITY)) return null;
  try {
    const response = await requestBackend(profile, {
      operation: OPERATION, body: { schemaVersion: 1 }, requiredCapabilities: [CAPABILITY],
    }, {
      ...backend.transportOptions,
      ...(deadlineMs === undefined ? {} : { deadlineMs }),
      ...(signal ? { signal } : {}),
    });
    return parseRestingAgents(response?.result?.agents);
  } catch {
    return null;
  }
}

/** The Agent of `resting` that rests from this row's Session, by the Session
 * its backend names. A Chat Agent rests from no terminal, so the row that
 * the app binds to it now says it. */
export function restingAgentOf(session, resting) {
  if (session.liveness.state !== "exited") return null;
  const { state, agents } = session.clientProjection;
  const found = resting?.find((agent) => agent.session
    ? agent.session.sessionId === session.sessionId && agent.session.workspaceId === session.workspaceId
    : state === "current" && agents[0]?.id === agent.agentId);
  return found ? { agentId: found.agentId, name: found.name, sinceMs: found.sinceMs } : null;
}

/** What a listing's LIVE column says of an Agent that rests: for how long,
 * where that is known. */
export const restingFor = (sinceMs, nowMs) =>
  sinceMs === undefined ? "resting" : `resting ${formatDuration(nowMs - sinceMs)}`;
