import { successorNote } from "./agent-current-session.mjs";
import { isSessionUnavailable, sessionUnavailableFailure } from "./send-target-session.mjs";
import { registrationStateNow, restingTerminal } from "./send-unlisted-target.mjs";

/** After a restart or account switch the app-written registry can still name
 * the predecessor until a running app re-projects it. Only a send that the
 * registered Session refused, with nothing written, because it exited or its
 * Hmux Host can't be reached, asks the backend once, by the Agent's ID, where
 * it runs now (currentAgentSessionSuccessor): the backend's binding, not the
 * refusal, says the Agent moved. Unregistered Session targets, remote
 * bindings and idempotent broker input never follow. Returns what the backend
 * said, `{ current }` once the Session to send to is named, or null. */
async function successorAfterRefusal(error, agent, opts, findSuccessor) {
  if (!isSessionUnavailable(error) || typeof agent === "string" ||
    opts.idempotencyKey !== undefined || !findSuccessor) {
    return null;
  }
  let lookup = null;
  try {
    lookup = await findSuccessor(agent);
  } catch {
    // The registered Session's own failure stays the answer.
  }
  if (!lookup?.current) return lookup;
  process.stderr.write(successorNote(agent, lookup.current, "Sending to the current Session."));
  return lookup;
}

/** The input `first()` sends, or, when the registered Session refused it as
 * unavailable, the input `successor(found)` sends to the Session the backend
 * binds the Agent to now, or that `resting(found, backend)` gives the Agent whose
 * terminal rests there, unless no message wakes it (null). Either refusal
 * names the registration it matched; without a Session to follow, what the
 * backend said of the Agent instead (registrationStateNow). */
export async function followingSuccessor(agent, { first, successor, resting }, { registry, opts, findSuccessor }) {
  try {
    return await first();
  } catch (error) {
    const lookup = await successorAfterRefusal(error, agent, opts, findSuccessor);
    const found = lookup?.current;
    const asleep = lookup?.backend ? restingTerminal(agent, lookup.observation) : null;
    const woken = asleep && await resting?.(asleep, lookup.backend);
    if (woken) return woken;
    if (!found) throw sessionUnavailableFailure(error, registry, agent, registrationStateNow(agent.id, lookup));
    try {
      return await successor(found);
    } catch (successorError) {
      throw sessionUnavailableFailure(successorError, registry, found.sessionId);
    }
  }
}
