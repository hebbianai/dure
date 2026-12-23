import { BackendProfileError, loadBackendProfiles, sshProfileReferences } from "./backend-profiles.mjs";
import { backendReleaseNotice } from "./backend-release.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "./backend-ssh-references.mjs";
import { folderQuestionNotices, loginWaitNotices } from "./run-startup-gate.mjs";
import { hostBuildNotices } from "./session-host-build.mjs";
import { namingProjection } from "./session-naming.mjs";
import {
  SESSION_QUERY_SCHEMA_VERSION,
  sessionIdentity,
  sessionPageNotice,
} from "./session-query.mjs";
import { SESSION_TABLE_HEADER, sessionTableIds, sessionTableRow } from "./session-table.mjs";

const LIST_KIND = "dure.sessions.list";
const NO_CATALOG_BACKEND_ID = "local";

/** What names the backend behind `profile`, which answered `report`: the
 * generation the answer was checked against and the host keys the profile pins.
 * Null where they can't name it. The generation alone is the server's word. */
function backendIdentity(profile, report, hostKeysOf) {
  const generation = report.source?.backend?.generation;
  const hostKeys = profile?.transport?.kind === "ssh" ? hostKeysOf(profile) : null;
  return generation && hostKeys?.length > 0 ? JSON.stringify([generation, hostKeys]) : null;
}

function hostKeysFromEnvironment(profile) {
  try {
    return resolveBackendSshReferencesFromEnvironment(sshProfileReferences(profile)).hostKeys();
  } catch {
    return null;
  }
}

/** How much a row says of who runs in its Session: the Agent as this
 * computer's app knows it, which is by one profile, or only as the backend
 * does, or nobody. */
const naming = (session) =>
  session.clientProjection.agents.length > 0 ? 2 : namingProjection(session).agents.length > 0 ? 1 : 0;

/** `results` with the Sessions each profile's rows are listed for. A backend
 * that several profiles reach, as a server added as two SSH Hosts, is listed
 * once: under the first that answered whole, whose name the others carry as
 * `sameBackendAs`. Another's row is listed where that one has none for the
 * Session, or says less of its Agent. */
function listedOnce(results) {
  const backends = new Map();
  for (const result of results) {
    if (result.report.kind !== LIST_KIND || result.identity === null) continue;
    backends.set(result.identity, [...(backends.get(result.identity) ?? []), result]);
  }
  const shown = new Map();
  for (const answers of backends.values()) {
    const whole = answers.find(({ report }) => !report.truncation.items) ?? answers[0];
    const rows = new Map();
    for (const answer of [whole, ...answers.filter((other) => other !== whole)]) {
      for (const session of answer.report.sessions) {
        const identity = sessionIdentity(session) ?? session;
        const row = rows.get(identity);
        if (!row || naming(session) > naming(row.session)) rows.set(identity, { answer, session });
      }
    }
    for (const answer of answers) {
      shown.set(answer, {
        ...(answer === whole ? {} : { sameBackendAs: whole.backendProfileId }),
        sessions: [...rows.values()].filter((row) => row.answer === answer).map((row) => row.session),
      });
    }
  }
  return results.map((result) => ({ sessions: result.report.sessions, ...result, ...shown.get(result) }));
}

function backendEntry({ backendProfileId, sameBackendAs, report }) {
  if (report.kind !== LIST_KIND) {
    return {
      backendProfileId,
      status: "error",
      durationMs: report.durationMs,
      error: report.error,
    };
  }
  return {
    backendProfileId,
    ...(sameBackendAs === undefined ? {} : { sameBackendAs }),
    status: "ok",
    durationMs: report.durationMs,
    source: report.source,
    inventoryComplete: report.inventoryComplete,
    observationComplete: report.observationComplete,
    aliveComplete: report.aliveComplete,
    truncation: report.truncation,
    ...(report.pagination ? { pagination: report.pagination } : {}),
    ...(report.backendRelease ? { release: report.backendRelease } : {}),
  };
}

function mergeBackendReports(results, startedAt) {
  const answered = results.filter(({ report }) => report.kind === LIST_KIND);
  const complete = answered.length === results.length;
  // Each backend's own answer: another profile's says the same of it.
  const listed = answered.filter(({ sameBackendAs }) => sameBackendAs === undefined);
  const omittedCount = listed.reduce(
    (total, { report }) => total + report.truncation.omittedCount,
    0,
  );
  return {
    schemaVersion: SESSION_QUERY_SCHEMA_VERSION,
    apiVersion: "dure.sessions/v1",
    kind: LIST_KIND,
    complete,
    inventoryComplete: complete && listed.every(({ report }) => report.inventoryComplete),
    observationComplete: listed.every(({ report }) => report.observationComplete),
    // An unreachable backend may run live Sessions nobody could list.
    aliveComplete: complete && listed.every(({ report }) => report.aliveComplete),
    partial: !complete || listed.some(({ report }) => report.partial),
    observedAtMs: Date.now(),
    durationMs: Math.max(0, Date.now() - startedAt),
    source: { kind: "all_backends", appDaemonRequired: false },
    limits: results[0].report.limits,
    truncation: {
      items: listed.some(({ report }) => report.truncation.items),
      omittedCount,
    },
    backends: results.map(backendEntry),
    sessions: answered.flatMap(({ backendProfileId, sessions }) =>
      sessions.map((session) => ({ backendProfileId, ...session })),
    ),
  };
}

/** Each backend answers or fails on its own, so one that is down cannot hide
 * the others. A catalog that does not exist yet means only this machine, read
 * through Hmux as plain `dure ls` does, so listing never starts a service just
 * to write one. A catalog that exists but cannot be read is an error: guessing
 * "this machine only" would silently drop every remote backend. */
export async function collectAllBackendsSessionQuery({
  query,
  collect,
  resolveBackend,
  loadCatalog = loadBackendProfiles,
  hostKeysOf = hostKeysFromEnvironment,
}) {
  const startedAt = Date.now();
  let profiles;
  try {
    profiles = loadCatalog().profiles;
  } catch (error) {
    if (
      !(error instanceof BackendProfileError) ||
      error.code !== "backend_profiles_config_missing"
    ) {
      return collect({ ...query, backend: { error } });
    }
  }
  const listBackend = async (id) => {
    try {
      return await collect({ ...query, backend: await resolveBackend(id) });
    } catch (error) {
      // Remote runtimes update independently, so a response this client
      // cannot process has to stay that one backend's failure.
      return collect({ ...query, backend: { error } });
    }
  };
  const results = profiles
    ? await Promise.all(
        profiles.map(async (profile) => {
          const report = await listBackend(profile.id);
          return {
            backendProfileId: profile.id,
            identity: backendIdentity(profile, report, hostKeysOf),
            report,
          };
        }),
      )
    : [
        {
          backendProfileId: NO_CATALOG_BACKEND_ID,
          identity: null,
          report: await collect({ ...query, backend: null }),
        },
      ];
  return mergeBackendReports(listedOnce(results), startedAt);
}

function backendNotices(backend, { sessions }) {
  if (backend.status === "error") {
    const { code, message } = backend.error;
    return [`Backend ${backend.backendProfileId} unavailable: ${code}${message ? `: ${message}` : ""}`];
  }
  if (backend.sameBackendAs !== undefined) {
    if (sessions.length === 0) return [];
    return [`Backend ${backend.backendProfileId} is the same backend as ${backend.sameBackendAs}: its agents are listed once.`];
  }
  const notice = sessionPageNotice(backend);
  return [
    notice ? `${backend.backendProfileId}: ${notice}` : null,
    backendReleaseNotice(backend.backendProfileId, backend.release),
  ].filter(Boolean);
}

export function formatAllBackendsSessionQuery(report) {
  const unavailable = report.backends.some((backend) => backend.status === "error");
  // An unreachable backend may still be running sessions, so an empty table
  // only means "no sessions" when every backend answered.
  const show = sessionTableIds(report.sessions);
  const table = report.sessions.length > 0
    ? [
        `BACKEND\t${SESSION_TABLE_HEADER}`,
        ...report.sessions.map(
          (session) => `${session.backendProfileId}\t${sessionTableRow(session, show)}`,
        ),
      ]
    : unavailable ? [] : ["No Dure sessions."];
  return [...table, ...folderQuestionNotices(report.sessions, show), ...loginWaitNotices(report.sessions),
    ...hostBuildNotices(report.sessions),
    ...report.backends.flatMap((backend) => backendNotices(backend, report))].join("\n");
}
