import { backendReleaseCurrency, observeBackendRelease } from "./backend-release.mjs";
import { runBoundedCommand } from "./bounded-command.mjs";
import { readTurnModels } from "./agent-turn-model.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { readAgentNames } from "./listed-agent-names.mjs";
import { readRecoveryWaits, sessionLimitStop } from "./recovery-waits.mjs";
import { readRestingAgents, restingAgentOf } from "./resting-agents.mjs";
import { asksBackendForAgents, listBackendProjections, readBackendProjection } from "./session-backend-projection.mjs";
import { attachChatRuntimes } from "./session-chat-runtime.mjs";
import { collectAliveSessionQuery, collectLiveFirstSessionQuery } from "./session-census.mjs";
import { namingProjection, withGivenNames } from "./session-naming.mjs";
import {
  capabilitiesManifestOf,
  preserveCapabilitiesManifest,
} from "./hmux-capabilities-cache.mjs";
import { DEFAULT_SESSION_QUERY_DEADLINE_MS } from "./session-query.mjs";
import { attachFolderQuestions } from "./session-folder-question.mjs";
import { installedHostBuild, sessionHostBuild } from "./session-host-build.mjs";

// What `dure ls` and `dure inspect` collect: the session census, plus what the
// backend that owns a listing reports beside it and the build this machine's
// Hmux installs, each read once for the whole listing and alongside it, within
// its deadline.

/** The collector for one query. --alive (`alive`) filters every page of the
 * census; a plain listing puts every live Session of the census first. A Hmux
 * listing of this machine (no `backend`) reads its backend facts from
 * `localBackend`, the managed local backend as its catalog records it
 * (recordedLocalBackend), so listing still never starts a service. */
export function sessionQueryCollector({ alive = false, localBackend = null, clientVersion }) {
  return withBackendRelease(
    withInstalledHostBuild(
      withRecoveryWaits(
        withAgentNames(
          withTurnModels(
            withRestingAgents(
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
            { localBackend },
          ),
          { localBackend },
        ),
        { localBackend },
      ),
    ),
    { clientVersion, localBackend },
  );
}

const ROW_REPORTS = new Set(["dure.sessions.list", "dure.sessions.show"]);

/** `report` with its rows replaced by `map(rows)`: every row of a listing,
 * the one row of a show. Any other report is returned as it is. */
async function mapReportSessions(report, map) {
  if (report.kind === "dure.sessions.list") {
    return preserveCapabilitiesManifest(report, { ...report, sessions: await map(report.sessions) });
  }
  return report.kind === "dure.sessions.show"
    ? preserveCapabilitiesManifest(report, { ...report, session: (await map([report.session]))[0] })
    : report;
}

/** Each row's Agents whose recovery continues them by itself after a usage
 * limit resets, as the backend that owns the listing reports them: a backend
 * listing uses its own list, and a Hmux listing of this machine the managed
 * local backend's (`localBackend`). `recoveryWaits` is null when that backend
 * cannot say. `limitStop` is the limit it is stopped at that nothing continues
 * (sessionLimitStop). The answer is read alongside the listing, within its
 * deadline. */
export function withRecoveryWaits(collect, {
  localBackend = null,
  readWaits = readRecoveryWaits,
} = {}) {
  return async (query) => {
    const [report, answer] = await Promise.all([
      collect(query),
      readWaits(query.backend ?? localBackend, {
        requestBackend: query.requestBackend,
        deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
        signal: query.signal,
      }),
    ]);
    const attach = (session) => {
      const recoveryWaits = answer && answer.waits.filter((wait) =>
        namingProjection(session).agents.some((agent) => agent.id === wait.agentId));
      return { ...session, recoveryWaits,
        limitStop: recoveryWaits?.length ? null : sessionLimitStop(session, answer?.limits) };
    };
    return mapReportSessions(report, (sessions) => sessions.map(attach));
  };
}

/** Each Agent a row names also says the name the backend that owns the
 * listing keeps for it (`givenName`), which is what the row calls it (#2690):
 * the name `dure runs rename` or the app gave it, also while the app's own
 * list still has an earlier one. The backend is asked once for the Agents of
 * every row, after they are named, and only within what is left of the
 * listing's deadline since it began, so one that doesn't answer adds no wait.
 * Rows stay as they are when it cannot say. */
export function withAgentNames(collect, {
  localBackend = null,
  readNames = readAgentNames,
} = {}) {
  return async (query) => {
    const until = Date.now() + (query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS);
    const report = await collect(query);
    const rows = report.sessions ?? (report.session ? [report.session] : []);
    const agentIds = rows.flatMap((session) => namingProjection(session).agents.map((agent) => agent.id));
    const deadlineMs = until - Date.now();
    const read = agentIds.length > 0 && deadlineMs > 0
      ? await readNames(query.backend ?? localBackend, agentIds, {
        requestBackend: query.requestBackend, deadlineMs, signal: query.signal,
      }) : null;
    const names = read?.names;
    return names?.size ? mapReportSessions(report, (sessions) => sessions.map((session) => withGivenNames(session, names))) : report;
  };
}

/** Each exited row also says which Agent rests from it, and since when
 * (`resting`), as the backend that owns the listing reports them, asked once
 * and only when a row has exited. It is null for every other row, and when
 * that backend cannot say. */
export function withRestingAgents(collect, {
  localBackend = null,
  readResting = readRestingAgents,
} = {}) {
  return async (query) => {
    const report = await collect(query);
    const rows = report.sessions ?? (report.session ? [report.session] : []);
    const resting = rows.some((session) => session.liveness?.state === "exited")
      ? await readResting(query.backend ?? localBackend, {
        requestBackend: query.requestBackend,
        deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
        signal: query.signal,
      }) : null;
    return mapReportSessions(report, (sessions) => sessions.map((session) => ({
      ...session, resting: resting ? restingAgentOf(session, resting) : null,
    })));
  };
}

const liveAgentIds = (session) => session.liveness.state === "alive"
  ? namingProjection(session).agents.map(({ id }) => id).filter(isDureDomainIdV1) : [];

/** Tell the backend which conversation the Host already reported, unless
 * two Sessions name one Agent and only the backend knows which it runs in. */
export function turnModelRequests(rows) {
  const asked = new Map();
  for (const session of rows) {
    const conversationId = session.runtime?.conversationIdentity?.conversationId;
    for (const agentId of liveAgentIds(session)) {
      const known = conversationId && !asked.has(agentId);
      asked.set(agentId, { agentId, ...(known ? { running: { sessionId: session.sessionId, conversationId } } : {}) });
    }
  }
  return asked;
}

/** Each live row also says what the latest turn of its Agents ran on
 * (`turnModels`), read once for the whole listing after the Agents are named,
 * within its deadline. The census has asked each row's Host which conversation
 * it runs, so the request says it. It is empty for a row without such an
 * Agent, and null when the backend that owns the listing cannot say. */
export function withTurnModels(collect, {
  localBackend = null,
  readModels = readTurnModels,
} = {}) {
  return async (query) => {
    const report = await collect(query);
    const rows = report.sessions ?? (report.session ? [report.session] : []);
    const asked = turnModelRequests(rows);
    const models = asked.size === 0 ? [] : await readModels(query.backend ?? localBackend, [...asked.values()], {
      requestBackend: query.requestBackend,
      deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
      signal: query.signal,
    });
    return mapReportSessions(report, (sessions) => sessions.map((session) => {
      const own = liveAgentIds(session);
      return { ...session, turnModels: own.length === 0 ? []
        : models && models.filter(({ agentId }) => own.includes(agentId)) };
    }));
  };
}

/** Each live row the app names no Agent for also says which Agents the
 * backend that owns the listing binds to it, read after the census within its
 * deadline: a listing of this machine's backend asks it, and a Hmux listing
 * of this machine the managed local backend. `backendProjection` is shaped
 * like `clientProjection`; it is null for the rows the app names Agents for,
 * the rows that are not alive, the rows of a backend reached over SSH, and
 * when that backend cannot say. */
const MAX_BACKEND_PROJECTION_CONCURRENCY = 6;

async function mapWithConcurrency(items, concurrency, fn) {
  const results = new Array(items.length);
  let next = 0;
  const workerCount = Math.min(concurrency, items.length);
  await Promise.all(Array.from({ length: workerCount }, async () => {
    while (next < items.length) {
      const index = next;
      next += 1;
      results[index] = await fn(items[index]);
    }
  }));
  return results;
}

export function withBackendProjections(collect, {
  localBackend = null,
  listProjections = listBackendProjections,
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
    return mapReportSessions(report, async (sessions) => {
      const asked = sessions.filter((session) => asksBackendForAgents(backend, session));
      const projections = asked.length === 0 ? [] : await listProjections(backend, asked, options) ??
        await mapWithConcurrency(asked, MAX_BACKEND_PROJECTION_CONCURRENCY,
          (session) => readProjection(backend, session, options));
      const projected = new Map(asked.map((session, index) => [session, projections[index]]));
      return sessions.map((session) => ({ ...session, backendProjection: projected.get(session) ?? null }));
    });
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
    return mapReportSessions(report, (sessions) => attach(sessions, backend, options));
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
    return mapReportSessions(report, (sessions) => attach(sessions, localBackend, options));
  };
}

const HMUX_MANIFEST_OUTPUT_BYTES = 64 * 1024;

/** The build this machine's Hmux starts new Hosts from, as its manifest names
 * it, or null when it cannot say within the deadline. */
async function readInstalledHostBuild({ hmuxCommand, deadlineMs, signal }) {
  const result = await runBoundedCommand([hmuxCommand, "capabilities", "--json"], {
    timeoutMs: deadlineMs,
    maxCaptureBytes: HMUX_MANIFEST_OUTPUT_BYTES,
    signal,
  });
  if (result.kind !== "success") return null;
  try {
    return installedHostBuild(JSON.parse(result.stdout || ""));
  } catch {
    return null;
  }
}

/** Each row of a Hmux listing of this machine says whether its Host runs
 * the build that Hmux starts new Hosts from (#2694): the one bundled with the
 * Dure this command runs from. It is read once the listing answered, within
 * the query's deadline like each layer here, so a refused query runs nothing
 * more. A listing through a backend leaves it unknown: a backend does not say
 * which build it installs. */
export function withInstalledHostBuild(collect, { read = readInstalledHostBuild } = {}) {
  return async (query) => {
    const report = await collect(query);
    if (!ROW_REPORTS.has(report.kind) || report.source?.kind !== "local_hmux") return report;
    const cachedManifest = read === readInstalledHostBuild
      ? capabilitiesManifestOf(report)
      : undefined;
    const installedId = cachedManifest !== undefined
      ? installedHostBuild(cachedManifest)
      : await read({
          hmuxCommand: query.hmuxCommand ?? "hmux",
          deadlineMs: query.deadlineMs ?? DEFAULT_SESSION_QUERY_DEADLINE_MS,
          signal: query.signal,
        });
    return mapReportSessions(report, (sessions) => sessions.map((session) => ({
      ...session,
      hostBuild: sessionHostBuild(session.hostBuild?.id, installedId),
    })));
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
