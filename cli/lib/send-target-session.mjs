import { agentDisplayName, qualifiedAgentName } from "./client-registry.mjs";
import { SendFailure } from "./send-failure.mjs";
import { shortId } from "./short-id.mjs";

/** The refusals of a `dure send` whose target Session took nothing because it
 * has exited or its Hmux Host can't be reached. A Host that can't be reached
 * does not show that the Session's processes exited, so it is reported as it
 * is. Terminal input, structured chat input and tracked messages throw these
 * shapes, so `dure send` can follow a registry Agent to its current Session or
 * say which registration it matched. Each code says what the Session is,
 * after "Session <ID>" and after "matched Session <ID>, which". */
const SESSION_STATES = {
  dure_send_session_exited: () => "has exited",
  dure_send_session_unreachable: (detail) => `can't be reached through its Hmux Host${detail ? ` (${detail})` : ""}`,
};

/** The Hmux refusals, with nothing written, that these codes report. */
const HMUX_REFUSALS = new Map([
  ["hmux_session_exited", "dure_send_session_exited"],
  ["hmux_endpoint_unavailable", "dure_send_session_unreachable"],
]);

function unavailable(code, sessionId, detail) {
  const state = SESSION_STATES[code](detail);
  return Object.assign(new SendFailure(code, `Session ${shortId(sessionId)} ${state}. Nothing was sent.`), { sessionId, state });
}

export function sessionExitedError(sessionId) {
  return unavailable("dure_send_session_exited", sessionId);
}

/** What Hmux answered input to a registered Session with, as one of these
 * refusals, when that answer says the Session took nothing because it exited
 * or no Host listens where its discovery record points; null otherwise. */
export function hmuxSessionUnavailable(sessionId, error) {
  const code = error?.deliveryState === "not_written" ? HMUX_REFUSALS.get(error.code) : undefined;
  return code ? unavailable(code, sessionId, error.message) : null;
}

export function isSessionUnavailable(error) {
  return Object.hasOwn(SESSION_STATES, error?.code ?? "");
}

function nameWords(name) {
  return String(name).toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((word) => word.length > 1);
}

/** Where else the sender may mean, each Agent under the first that fits: the
 * Agents the app's list records on the same conversation, then those with a
 * word of the name in common. */
const OTHER_AGENTS = [
  ["Agents with the same conversation", (agent) => (candidate) =>
    Boolean(agent.conversationId) && candidate.conversationId === agent.conversationId],
  ["Agents with similar names", (agent) => {
    const words = new Set(nameWords(agentDisplayName(agent)));
    return (candidate) => nameWords(agentDisplayName(candidate)).some((word) => words.has(word));
  }],
];

export const FIND_LIVE = "Find a live Agent with: dure ls --alive";

/** A failed send as it is reported: any failure but an unavailable target is
 * itself. A name selects a registry record, not a live Agent: an unavailable
 * match says which registration and Session it was, so it is not read as
 * every Agent with that name being down. Other Agents suggest where to
 * resend; they do not prove the suggested Agent is alive. When the backend
 * could not be read, or runs the Agent otherwise now (`instead`, `{ code,
 * message, cause? }`), that is said instead, under its code. */
export function sessionUnavailableFailure(error, registry, agent, instead) {
  if (!isSessionUnavailable(error)) return error;
  const refusal = (message, { code = error.code, cause } = {}) =>
    Object.assign(new SendFailure(code, message, { cause }), { sessionId: error.sessionId, state: error.state });
  if (typeof agent === "string") return refusal(`${error.message}\n${FIND_LIVE}`);
  const matched = `${qualifiedAgentName(agent)} matched Session ${shortId(error.sessionId)}, which ${error.state}. Nothing was sent.`;
  if (instead) return refusal(`${matched}\n${instead.message}`, instead);
  let others = (registry?.agents ?? []).filter((candidate) => candidate !== agent && candidate.sessionId !== error.sessionId);
  const hints = OTHER_AGENTS.flatMap(([label, fits]) => {
    const named = others.filter(fits(agent));
    others = others.filter((candidate) => !named.includes(candidate));
    return named.length ? [`${label}: ${named.slice(0, 5).map(qualifiedAgentName).join(", ")}`] : [];
  });
  return refusal([matched, ...hints, FIND_LIVE].join("\n"));
}
