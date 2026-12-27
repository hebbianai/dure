import { callerSession } from "./caller-session.mjs";
import { isDureDomainIdV1 } from "./protocol-identity.mjs";

/** Names the Dure Agent a Chat agent's own tool processes run for. The
 * backend's structured runtime sets it for the provider's tool shells, so a
 * `dure run` started there can record that Agent as the new Run's parent. It
 * identifies the calling agent only: anything the CLI starts on its own
 * behalf, such as a local backend, must not inherit it. */
export const CALLER_AGENT_ID_ENVIRONMENT = "DURE_AGENT_ID";

/** What this process's environment says about the agent it runs for: the
 * Agent a Chat agent's tool shell names (`{ agentId }`), or else the exact
 * Hmux Session it runs in (`{ session }`), or null. Inside a Chat runtime
 * HMUX_SESSION_ID, when set, is the runtime's own managed Session rather than
 * a terminal the agent owns, so the Agent comes first. Like the dure send
 * header, it names no authenticated identity. */
export function callerClaim(environment = process.env) {
  const agentId = environment[CALLER_AGENT_ID_ENVIRONMENT];
  if (isDureDomainIdV1(agentId)) return { agentId };
  const session = callerSession(environment);
  return session ? { session } : null;
}

/** Whether nobody can be at this command to answer what it asks: none of its
 * streams is a terminal, as in a cron job, a background script or `ssh` without
 * -t. A person who pipes or redirects one of them still has another. */
export function nobodyAtTerminal(streams = [process.stdin, process.stdout, process.stderr]) {
  return streams.every((stream) => stream.isTTY !== true);
}

/** Only a person typing at a terminal gets the person mark. Unidentified
 * jobs and piped commands keep no origin, just as agent tool calls do. */
export function personAtTerminal(environment = process.env, input = process.stdin, output = process.stdout) {
  return callerClaim(environment) === null && input.isTTY === true && output.isTTY === true;
}
