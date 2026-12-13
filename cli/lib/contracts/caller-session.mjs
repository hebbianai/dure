import { CALLER_AGENT_ID_ENVIRONMENT } from "./caller-agent-environment.mjs";
import { isDureDomainIdV1 } from "./protocol-identity.mjs";

/** The exact Hmux Session this process runs in, when its environment names
 * one. Agents started in a Dure terminal pane inherit these variables. It
 * names no authenticated identity: the backend resolves it to the Agent
 * bound to that Session, as for a `dure send` header. */
export function callerSession(environment = process.env) {
  const session = {
    sessionId: environment.HMUX_SESSION_ID,
    workspaceId: environment.HMUX_WORKSPACE_ID,
  };
  return isDureDomainIdV1(session.sessionId) && isDureDomainIdV1(session.workspaceId)
    ? session
    : null;
}

/** What this process says about the agent it runs as: a Chat agent's own
 * Agent (its structured runtime sets DURE_AGENT_ID; inside that runtime
 * HMUX_SESSION_ID, when set, is the runtime's own managed Session rather than
 * a terminal the agent owns, so the Agent comes first), otherwise the exact
 * Session it runs in, or null. A Run records it as its parent, and a message
 * left for a computer names its sender by it. Like callerSession, it is a
 * claim the backend resolves, not an authenticated identity. */
export function callerAgentClaim(environment = process.env) {
  const agent = { agentId: environment[CALLER_AGENT_ID_ENVIRONMENT] };
  if (isDureDomainIdV1(agent.agentId)) return agent;
  const session = callerSession(environment);
  return session ? { session } : null;
}
