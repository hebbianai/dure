// Which Agents a listed Session's row names, and the account each runs on.
// The app's Agent list names most rows; a live Session it names none for is
// named by the Chat runtime that runs in it (#1791) or by the backend's
// terminal binding (#1295), and an exited one by the Agent that rests from it
// (#3928), each with the name the backend records for the
// Agent (#2003). Whichever list names an Agent, the name its backend keeps for
// it (`givenName`, listed-agent-names.mjs) is what the row calls it (#2690).

const MAX_PROJECTED_AGENTS = 8;

/** How the Agents bound to one Session project onto its row, whichever list
 * binds them: none is absent; a runtime whose generation is not exact cannot
 * tell which binding is current; bindings to an earlier generation of the
 * Session are stale; exactly one binding to this generation is current. */
export function bindingProjection(candidates, { exactRuntimeGeneration, exact, project }) {
  if (candidates.length === 0) return { state: "absent", agents: [] };
  const matched = exactRuntimeGeneration ? candidates.filter(exact) : [];
  const state = !exactRuntimeGeneration ? "runtime_unknown"
    : matched.length === 0 ? "stale"
      : matched.length === 1 ? "current" : "ambiguous";
  const shown = matched.length > 0 ? matched : candidates;
  return { state, agents: shown.slice(0, MAX_PROJECTED_AGENTS).map(project) };
}

/** The projection that names a row's Agents: the app's; for a live Session
 * the app names none for, the Chat runtime that runs in it (#1791), the Agent
 * that rests from it (#3928), or else
 * the backend's binding, such as a Run started without a window that no app
 * registered (#1295). */
export function namingProjection(session) {
  if (session.clientProjection.agents.length > 0) return session.clientProjection;
  const chat = session.chatRuntime;
  if (chat) {
    return { state: "current", agents: [{ id: chat.agentId, name: chat.name, ...kept(chat),
      accountReference: chat.accountReference }] };
  }
  const rests = session.resting;
  if (rests) return { state: "current", agents: [{ id: rests.agentId, name: rests.name, ...kept(rests) }] };
  return session.backendProjection?.agents.length ? session.backendProjection : session.clientProjection;
}

const kept = ({ givenName }) => (givenName === undefined ? {} : { givenName });

/** `session` with the name its backend keeps for each Agent that any of its
 * lists names (`givenName`), from `names`: Agent ID to name. An Agent the
 * backend keeps no name for stays as it was. */
export function withGivenNames(session, names) {
  const named = (entry, id) => (names.has(id) ? { ...entry, givenName: names.get(id) } : entry);
  const projected = (projection) => projection &&
    { ...projection, agents: projection.agents.map((agent) => named(agent, agent.id)) };
  const bound = (entry) => entry && named(entry, entry.agentId);
  return {
    ...session,
    clientProjection: projected(session.clientProjection),
    ...(session.backendProjection === undefined ? {} : { backendProjection: projected(session.backendProjection) }),
    ...(session.chatRuntime === undefined ? {} : { chatRuntime: bound(session.chatRuntime) }),
    ...(session.resting === undefined ? {} : { resting: bound(session.resting) }),
  };
}
