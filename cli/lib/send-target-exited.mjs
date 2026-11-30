import { agentDisplayName } from "./client-registry.mjs";

/** The refusal of a `dure send` whose target Session has exited, before
 * anything was written. Terminal input, structured chat input and tracked
 * messages all throw this one shape, so `dure send` can follow a registry
 * Agent to its current Session or say which registration it matched. */
const SESSION_EXITED = "dure_send_session_exited";

export function sessionExitedError(sessionId) {
  return Object.assign(new Error(`Session ${sessionId} has exited. Nothing was sent.`), {
    code: SESSION_EXITED,
    sessionId,
  });
}

export function isSessionExited(error) {
  return error?.code === SESSION_EXITED;
}

function nameWords(name) {
  return String(name).toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((word) => word.length > 1);
}

const qualifiedName = (agent) =>
  agent.project ? `${agent.project}/${agentDisplayName(agent)}` : agentDisplayName(agent);
const FIND_LIVE = "Find a live Agent with: dure ls --alive";

/** What a failed send prints. A name selects a registry record, not a live
 * Agent: an exited match says which registration and Session it was, so it
 * is not read as every Agent with that name being down. Names suggest where
 * to resend; they do not prove the suggested Agent is alive. */
export function sendFailureMessage(error, registry, agent) {
  const message = error instanceof Error ? error.message : String(error);
  if (!isSessionExited(error)) return message;
  if (typeof agent === "string") return `${message}\n${FIND_LIVE}`;
  const words = new Set(nameWords(agentDisplayName(agent)));
  const similar = (registry?.agents ?? []).filter((candidate) =>
    candidate !== agent && candidate.sessionId !== error.sessionId &&
    nameWords(agentDisplayName(candidate)).some((word) => words.has(word)))
    .slice(0, 5).map(qualifiedName);
  return [
    `${qualifiedName(agent)} matched Session ${error.sessionId}, which has exited. Nothing was sent.`,
    ...(similar.length ? [`Agents with similar names: ${similar.join(", ")}`] : []),
    FIND_LIVE,
  ].join("\n");
}
