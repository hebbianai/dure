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
