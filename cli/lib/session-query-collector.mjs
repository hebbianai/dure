import { observeBackendRelease } from "./backend-release.mjs";
import { backendReleaseCurrency } from "./backend-release-record.mjs";
import { recordedManagedLocalProfile } from "./local-backend.mjs";
import { readRecoveryWaits } from "./recovery-waits.mjs";
import { asksBackendForAgents, readBackendProjection } from "./session-backend-projection.mjs";
import { attachChatRuntimes } from "./session-chat-runtime.mjs";
import { collectAliveSessionQuery, collectLiveFirstSessionQuery } from "./session-census.mjs";
import { namingProjection } from "./session-naming.mjs";
import { DEFAULT_SESSION_QUERY_DEADLINE_MS } from "./session-query.mjs";
import { attachFolderQuestions } from "./session-folder-question.mjs";

// What `dure ls` and `dure inspect` collect: the session census, plus what the
// backend that owns a listing reports beside it, each read once for the whole
// listing and alongside it, within its deadline.

/** The collector for one query. --alive (`alive`) filters every page of the
 * census; a plain listing puts every live Session of the census first. A Hmux
 * listing of this machine (no `backend`) reads its backend facts from the
 * managed local backend as its catalog records it, so listing still never
 * starts a service. */
export function sessionQueryCollector({ alive = false, backend = null, clientVersion }) {
  const localBackend = backend ? null : recordedLocalBackend();
  return withBackendRelease(
    withRecoveryWaits(
      withFolderQuestions(
        withBackendProjections(
          withChatRuntimes(
            alive ? collectAliveSessionQuery : collectLiveFirstSessionQuery,
            { localBackend },
          ),
          { localBackend },
        ),
        { localBackend },
      ),
      { localBackend },
    ),
    { clientVersion, localBackend },
  );
}

/** The managed local backend as this machine's catalog records it, or null:
 * a Hmux listing of this machine reads its backend facts there, and never
 * starts the service to do so. */
export function recordedLocalBackend() {
  const profile = recordedManagedLocalProfile();
  return profile && { profile, transportOptions: {} };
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
        namingProjection(session).agents.some((agent) => agent.id === wait.agentId)),
    });
    if (report.kind === "dure.sessions.list") {
      return { ...report, sessions: report.sessions.map(attach) };
    }
    return report.kind === "dure.sessions.show"
      ? { ...report, session: attach(report.session) }
      : report;
  };
}

/** Each live row the app names no Agent for also says which Agents the
 * backend that owns the listing binds to it, read after the census within its
 * deadline: a listing of this machine's backend asks it, and a Hmux listing
 * of this machine the managed local backend. `backendProjection` is shaped
 * like `clientProjection`; it is null for the rows the app names Agents for,
 * the rows that are not alive, the rows of a backend reached over SSH, and
 * when that backend cannot say. */
export function withBackendProjections(collect, {
  localBackend = null,
  readProjection = readBackendProjection,
} = {}) {
  return async (query) => {
    const report = await collect(query);
    const backend = query.backend ?? localBackend;
    const options = {
      requestBackend: query.requestBackend,
      deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
      signal: query.signal,
    };
    const attach = async (session) => ({
      ...session,
      backendProjection: asksBackendForAgents(backend, session)
        ? await readProjection(backend, session, options)
        : null,
    });
    if (report.kind === "dure.sessions.list") {
      return { ...report, sessions: await Promise.all(report.sessions.map(attach)) };
    }
    return report.kind === "dure.sessions.show"
      ? { ...report, session: await attach(report.session) }
      : report;
  };
}

/** Each row whose Agent stands at its provider's folder question says so
 * (`folderQuestion`), read from its Run's record after the Agents are named,
 * within the deadline. Rows that can't stand at it cost nothing. */
export function withFolderQuestions(collect, { localBackend = null, attach = attachFolderQuestions } = {}) {
  return async (query) => {
    const report = await collect(query);
    const backend = query.backend ?? localBackend;
    const options = {
      requestBackend: query.requestBackend,
      deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
      signal: query.signal,
    };
    if (report.kind === "dure.sessions.list") {
      return { ...report, sessions: await attach(report.sessions, backend, options) };
    }
    return report.kind === "dure.sessions.show"
      ? { ...report, session: (await attach([report.session], backend, options))[0] }
      : report;
  };
}

/** Each row a Chat runtime runs in says so (`chatRuntime`): its Agent, the
 * account it runs on and what its conversation says it is doing (#1791). A
 * listing through a backend carries it on each row; a Hmux listing of this
 * machine asks the managed local backend once, after the census, within its
 * deadline. */
export function withChatRuntimes(collect, {
  localBackend = null,
  attach = attachChatRuntimes,
} = {}) {
  return async (query) => {
    const report = await collect(query);
    if (query.backend || !localBackend || report.source?.kind !== "local_hmux") return report;
    const options = {
      deadlineMs: query.deadlineMs,
      probeBudgetMs: query.probeBudgetMs,
      requestBackend: query.requestBackend,
      signal: query.signal,
    };
    if (report.kind === "dure.sessions.list") {
      return { ...report, sessions: await attach(report.sessions, localBackend, options) };
    }
    return report.kind === "dure.sessions.show"
      ? { ...report, session: (await attach([report.session], localBackend, options))[0] }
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
