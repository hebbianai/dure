// The Chat runtime that runs in each Session of a Hmux listing of this
// machine (#1791). A Chat runtime's provider runs in a Session whose Host is
// never told when a turn starts, so the backend that runs the runtime adds its
// Agent and state to that Session's row (`chatRuntime`), and a listing through
// a backend carries it. A Hmux listing reads Hmux itself: it asks this
// machine's backend once for its own listing of the rows that may run one, and
// takes each row's `chatRuntime` where the backend saw the same live
// generation. A command given one exact Session asks for that row alone
// (`sessionChatAgent`). Reading never starts, stops or resends anything.
import { CAPABILITY_MISSING } from "./backend-request-failure.mjs";
import { collectSessionQuery, sessionIdentity } from "./session-query.mjs";
import { sameGeneration } from "./session-runtime-projection.mjs";

/** The Agent whose Chat runtime runs in one exact Session, as `backend`'s row
 * of it says: `{ agentId }`, null when none does or the backend answers that
 * it cannot show the Session, or `{ error }` when it did not say. */
export async function sessionChatAgent({ sessionId, workspaceId }, {
  backend,
  collect = collectSessionQuery,
  deadlineMs,
  requestBackend,
}) {
  const shown = await collect({ action: "show", sessionId, workspaceId, backend, deadlineMs, requestBackend });
  if (shown.kind === "dure.sessions.show") return { agentId: shown.session.chatRuntime?.agentId ?? null };
  return shown.error?.code === "backend_transport_remote_error" || CAPABILITY_MISSING.has(shown.error?.code)
    ? { agentId: null }
    : { error: shown.error };
}

/** Whether a row of a Hmux listing may run a Chat runtime it does not name: a
 * live non-shell Session the app names no Agent for. Plain `local-shell`
 * sessions never host a Chat runtime. */
function mayRunChatRuntime(session) {
  return !session.chatRuntime && session.liveness.state === "alive" &&
    session.provider?.id !== "local-shell" &&
    session.clientProjection.agents.length === 0;
}

/** `sessions` with the Chat runtime `backend` lists in each that may run one,
 * read in one request that lists those Sessions first. A backend that cannot
 * say leaves them as they are. */
export async function attachChatRuntimes(sessions, backend, {
  collect = collectSessionQuery,
  deadlineMs,
  probeBudgetMs,
  requestBackend,
  signal,
} = {}) {
  const candidates = sessions.filter(mayRunChatRuntime);
  if (candidates.length === 0) return sessions;
  const listed = await collect({
    action: "list",
    backend,
    deadlineMs,
    probeBudgetMs,
    requestBackend,
    signal,
    prioritized: candidates.map(({ sessionId, workspaceId }) => ({ sessionId, workspaceId })),
  });
  if (listed.kind !== "dure.sessions.list") return sessions;
  const byIdentity = new Map(listed.sessions.map((session) => [sessionIdentity(session), session]));
  return sessions.map((session) => {
    const shown = mayRunChatRuntime(session) ? byIdentity.get(sessionIdentity(session)) : undefined;
    return shown?.chatRuntime && sameGeneration(shown.runtime.generation, session.runtime.generation)
      ? { ...session, chatRuntime: shown.chatRuntime }
      : session;
  });
}
