import { backendReleaseCurrency, observeBackendRelease } from "./backend-release.mjs";
import { recordedManagedLocalProfile } from "./local-backend.mjs";
import { readRecoveryWaits } from "./recovery-waits.mjs";
import { collectAliveSessionQuery, collectLiveFirstSessionQuery } from "./session-census.mjs";
import { DEFAULT_SESSION_QUERY_DEADLINE_MS } from "./session-query.mjs";

// What `dure ls` and `dure inspect` collect: the session census, plus what the
// backend that owns a listing reports beside it, each read once for the whole
// listing and alongside it, within its deadline.

/** The collector for one query. --alive (`alive`) filters every page of the
 * census; a plain listing puts every live Session of the census first. A Hmux
 * listing of this machine (no `backend`) reads its backend facts from the
 * managed local backend as its catalog records it, so listing still never
 * starts a service. */
export function sessionQueryCollector({ alive = false, backend = null, clientVersion }) {
  const localProfile = backend ? null : recordedManagedLocalProfile();
  const localBackend = localProfile && { profile: localProfile, transportOptions: {} };
  return withBackendRelease(
    withRecoveryWaits(
      alive ? collectAliveSessionQuery : collectLiveFirstSessionQuery,
      { localBackend },
    ),
    { clientVersion, localBackend },
  );
}

/** Each row's Agents whose recovery continues them by itself after a usage
 * limit resets, as the backend that owns the listing reports them: a backend
 * listing uses its own list, and a Hmux listing of this machine the managed
 * local backend's (`localBackend`). `recoveryWaits` is null when that backend
 * cannot say. The list is read alongside the listing, within its deadline. */
export function withRecoveryWaits(collect, {
  localBackend = null,
  readWaits = readRecoveryWaits,
} = {}) {
  return async (query) => {
    const [report, waits] = await Promise.all([
      collect(query),
      readWaits(query.backend ?? localBackend, {
        requestBackend: query.requestBackend,
        deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
        signal: query.signal,
      }),
    ]);
    const attach = (session) => ({
      ...session,
      recoveryWaits: waits && waits.filter((wait) =>
        session.clientProjection.agents.some((agent) => agent.id === wait.agentId)),
    });
    if (report.kind === "dure.sessions.list") {
      return { ...report, sessions: report.sessions.map(attach) };
    }
    return report.kind === "dure.sessions.show"
      ? { ...report, session: attach(report.session) }
      : report;
  };
}

/** A listing also says how current its backend's release is (#1133), read
 * alongside the listing within its deadline. Like recovery waits, a Hmux
 * listing of this machine asks the managed local backend. */
export function withBackendRelease(collect, {
  clientVersion,
  localBackend = null,
  observe = observeBackendRelease,
} = {}) {
  return async (query) => {
    const backend = query.backend
      ? (query.backend.profile ? query.backend : null)
      : localBackend;
    if (query.action !== "list" || !backend) return collect(query);
    const [report, observation] = await Promise.all([
      collect(query),
      observe({
        profile: backend.profile,
        transportOptions: backend.transportOptions,
        deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
      }),
    ]);
    if (report.kind !== "dure.sessions.list") return report;
    return {
      ...report,
      backendRelease: {
        profileId: backend.profile.id,
        ...backendReleaseCurrency(observation, clientVersion),
      },
    };
  };
}
