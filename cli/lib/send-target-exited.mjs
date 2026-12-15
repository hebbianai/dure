import { agentDisplayName, qualifiedAgentName } from "./client-registry.mjs";
import { SendFailure } from "./send-failure.mjs";

/** The refusal of a `dure send` whose target Session has exited, before
 * anything was written. Terminal input, structured chat input and tracked
 * messages all throw this one shape, so `dure send` can follow a registry
 * Agent to its current Session or say which registration it matched. */
const SESSION_EXITED = "dure_send_session_exited";

function exited(sessionId, message) {
  return Object.assign(new SendFailure(SESSION_EXITED, message), { sessionId });
}

export function sessionExitedError(sessionId) {
  return exited(sessionId, `Session ${sessionId} has exited. Nothing was sent.`);
}

export function isSessionExited(error) {
  return error?.code === SESSION_EXITED;
}

function nameWords(name) {
  return String(name).toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((word) => word.length > 1);
}

const FIND_LIVE = "Find a live Agent with: dure ls --alive";

/** A failed send as it is reported: any failure but an exited target is
 * itself. A name selects a registry record, not a live Agent: an exited
 * match says which registration and Session it was, so it is not read as
 * every Agent with that name being down. Names suggest where to resend; they
 * do not prove the suggested Agent is alive. */
export function exitedTargetFailure(error, registry, agent) {
  if (!isSessionExited(error)) return error;
  if (typeof agent === "string") return exited(error.sessionId, `${error.message}\n${FIND_LIVE}`);
  const words = new Set(nameWords(agentDisplayName(agent)));
  const similar = (registry?.agents ?? []).filter((candidate) =>
    candidate !== agent && candidate.sessionId !== error.sessionId &&
    nameWords(agentDisplayName(candidate)).some((word) => words.has(word)))
    .slice(0, 5).map(qualifiedAgentName);
  return exited(error.sessionId, [
    `${qualifiedAgentName(agent)} matched Session ${error.sessionId}, which has exited. Nothing was sent.`,
    ...(similar.length ? [`Agents with similar names: ${similar.join(", ")}`] : []),
    FIND_LIVE,
  ].join("\n"));
}
