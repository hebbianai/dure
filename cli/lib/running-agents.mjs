// Which of several Agents of one name run now (#4028). `placed` Agents are Runs
// with their Agent's runtime `observation` (placeRuns).
import { agentRuntimeRepairTarget, agentRuntimeTerminalSession } from "./contracts/agent-runtime.mjs";
import { BOUNDED_BACKEND_SESSION_CATALOG_CAPABILITY, collectSessionQuery, sessionIdentity } from "./session-query.mjs";

/** Runtime states of an Agent that exists now; a closed or never-started
 * Agent is gone from the app's Agent list. */
const LIVE_STATES = new Set(["stable", "transitioning"]);

export const existsNow = ({ observation }) => LIVE_STATES.has(observation?.state);

/** Whether a placed Agent may run now: it exists, no change of its runtime was
 * left undone, and its Session isn't `silent` (withSessions). */
export const runsNow = (run) => existsNow(run) && !run.silent && !agentRuntimeRepairTarget(run.observation);

/** What a Session's row says of a program that isn't shown running: it exited,
 * or its Host takes no connection. Any other answer, such as none in time,
 * leaves open that it runs. */
const SILENT_HEALTH = new Map([["exited", "exited"], ["stale_transport", "unreachable"]]);

/** `placed` Agents of one backend, with `silent` and that `state` where its
 * listing doesn't show the Session of their terminal running. A runtime view
 * reads `stable` whether or not the program runs: it says which Session an
 * Agent is bound to. That doesn't prove an exit; it only lets an Agent that
 * is shown running win a name. One read lists them all, those Sessions first,
 * and a listing that can't be read changes nothing. */
export async function withSessions(placed, { backend, requestBackend }) {
  const sessions = placed.map(({ session, observation }) => session ?? agentRuntimeTerminalSession(observation));
  const asked = new Map(sessions.filter(Boolean).map((session) => [sessionIdentity(session), session]));
  if (asked.size === 0) return placed;
  const listed = await collectSessionQuery({ action: "list", backend, requestBackend, prioritized: [...asked.values()] });
  if (listed.kind !== "dure.sessions.list") return placed;
  const rows = new Map(listed.sessions.map((row) => [sessionIdentity(row), row]));
  // Only a backend with this capability puts the asked Sessions first.
  const lists = listed.inventoryComplete || backend.profile.expected?.capabilities?.includes(BOUNDED_BACKEND_SESSION_CATALOG_CAPABILITY);
  return placed.map((run, index) => {
    if (!sessions[index]) return run;
    const row = rows.get(sessionIdentity(sessions[index]));
    const silent = row ? SILENT_HEALTH.get(row.liveness.health) : lists ? "unreachable" : undefined;
    return silent ? { ...run, silent: true, state: silent } : run;
  });
}

/** The `placed` Agents of one backend that a name can mean for a command that
 * needs a running one: those that run now, or, when none does, those that
 * exist, or else all. All of them, too, while one can't be read, since it may
 * be the one meant. */
export async function runningAgents(placed, scope) {
  if (placed.some(({ observation }) => !observation)) return placed;
  const told = placed.filter(existsNow).length > 1 ? await withSessions(placed, scope) : placed;
  return [runsNow, existsNow].map((test) => told.filter(test)).find((agents) => agents.length > 0) ?? told;
}

/** Placed Runs (placeRuns) whose Agent runs now first, so that a list of
 * candidates shows it apart from the earlier Runs of its name. */
export const liveFirst = (placed) => [...placed.filter(runsNow), ...placed.filter((run) => !runsNow(run))];
