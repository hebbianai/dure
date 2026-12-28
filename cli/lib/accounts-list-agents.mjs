import { readTurnModels } from "./agent-turn-model.mjs";
import { listBackendProjections } from "./session-backend-projection.mjs";
import { collectLiveFirstSessionQuery } from "./session-census.mjs";
import { namingProjection } from "./session-naming.mjs";
import { DEFAULT_SESSION_QUERY_DEADLINE_MS } from "./session-query.mjs";
import { turnModelRequests, withRestingAgents } from "./session-query-collector.mjs";

const listSessions = withRestingAgents(collectLiveFirstSessionQuery);

/** Use only bulk reads, including over SSH. A missing row, an unreachable
 * Host or a binding to another generation cannot establish an exit. */
async function accountSessions(backend, options) {
  if (!backend.profile.expected?.capabilities?.includes("sessions.list")) return [];
  const report = await listSessions({ action: "list", backend, ...options });
  if (report.kind !== "dure.sessions.list" || options.signal.aborted) return [];
  const rows = report.sessions.filter((row) => row.liveness.exactGeneration);
  if (rows.every((row) => row.chatRuntime || row.resting)) return rows;
  const projections = await listBackendProjections(backend, rows, options);
  return rows.map((row, index) => ({ ...row, backendProjection: projections?.[index] }))
    .filter((row) => namingProjection(row).state === "current");
}

/** One deadline for the optional reads of every login on this backend.
 * Keep confirmed sessions even if the turn records take too long. */
async function readActivity(backend, requestBackend, ids) {
  const deadlineMs = DEFAULT_SESSION_QUERY_DEADLINE_MS;
  const controller = new AbortController();
  const options = { requestBackend, deadlineMs, signal: controller.signal };
  let timer;
  const expired = new Promise((resolve) => {
    timer = setTimeout(() => { controller.abort(); resolve(null); }, deadlineMs);
  });
  try {
    const rows = await Promise.race([accountSessions(backend, options).catch(() => null), expired]) ?? [];
    const running = new Map();
    for (const row of rows) {
      for (const { id } of namingProjection(row).agents) {
        if (row.liveness.state === "alive") running.set(id, true);
        if (row.liveness.state === "exited" && !running.has(id)) running.set(id, false);
      }
    }
    const known = turnModelRequests(rows);
    const asked = Array.from(ids, (agentId) => known.get(agentId) ?? { agentId });
    const models = options.signal.aborted ? null : await Promise.race([readTurnModels(backend, asked, options), expired]);
    const turns = new Map(models?.map(({ agentId, latestTurn }) => [agentId, latestTurn]));
    return { running, turns };
  } finally {
    clearTimeout(timer);
  }
}

const rank = (agent) => agent.running === null ? 1 : agent.running ? 0 : 2;
const byActivity = (a, b) => rank(a) - rank(b) || (b.latestTurnAtMs ?? -1) - (a.latestTurnAtMs ?? -1);

/** Enrich only the agents of accounts list, leaving login order, aliases
 * and the shared recovery summary intact. */
export async function listAccountAgents(listings, { backend, requestBackend, runningOnly, now }) {
  const accounts = listings.flatMap((listing) => listing.accounts).filter((account) => account.agents?.length);
  if (!accounts.length) return 0;
  const ids = new Set(accounts.flatMap(({ agents }) => agents.map(({ agentId }) => agentId)));
  const { running, turns } = await readActivity(backend, requestBackend, ids);
  const nowMs = now();
  let unknown = 0;
  for (const account of accounts) {
    account.agents = account.agents.map((agent) => {
      const live = running.get(agent.agentId) ?? null;
      if (live === null) unknown++;
      const turn = turns.get(agent.agentId);
      const latestTurnAtMs = turn?.atMs ?? null;
      return { ...agent, running: live, latestTurnAtMs,
        latestTurnAgeMs: latestTurnAtMs === null ? null : Math.max(0, nowMs - latestTurnAtMs),
        model: turn?.model ?? null };
    }).filter((agent) => !runningOnly || agent.running).sort(byActivity);
  }
  return unknown;
}
