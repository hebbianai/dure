import { readTurnModels } from "./agent-turn-model.mjs";
import { agentMayRunOn, placedOnHostOnly } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { readRestingAgents } from "./resting-agents.mjs";
import { listBackendProjections, NATIVE_SESSION_LIST_CAPABILITY } from "./session-backend-projection.mjs";
import { collectLiveFirstSessionQuery } from "./session-census.mjs";
import { namingProjection } from "./session-naming.mjs";
import { DEFAULT_SESSION_QUERY_DEADLINE_MS } from "./session-query.mjs";
import { turnModelRequests } from "./session-query-collector.mjs";

const TURN_DEADLINE_MS = 3000;

/** Bound the whole read even when a transport ignores cancellation. */
async function within(deadlineMs, read, onTimeout) {
  const controller = new AbortController();
  let timer;
  const expired = new Promise((resolve) => {
    timer = setTimeout(() => {
      onTimeout?.();
      controller.abort();
      resolve(null);
    }, deadlineMs);
  });
  try {
    return await Promise.race([read({ deadlineMs, signal: controller.signal, onTimeout }), expired]);
  } finally {
    clearTimeout(timer);
  }
}

async function accountSessions(backend, options) {
  const report = await collectLiveFirstSessionQuery({ action: "list", backend, ...options });
  if (report.kind !== "dure.sessions.list" || options.signal.aborted) return null;
  const rows = report.sessions;
  const projections = rows.every((row) => row.chatRuntime) ? [] : await listBackendProjections(backend, rows, options);
  const live = [];
  const uncertain = new Set();
  const ended = new Set();
  let complete = report.aliveComplete === true && backend.profile.expected.capabilities.includes(NATIVE_SESSION_LIST_CAPABILITY);
  for (const [index, row] of rows.entries()) {
    const session = { ...row, backendProjection: projections?.[index] };
    const { state, agents } = namingProjection(session);
    // An empty binding rules out every Agent. A missing answer could hide any one of them.
    if (!agents.length && !session.backendProjection && row.liveness.state !== "exited") complete = false;
    if (state === "current" && row.liveness.state === "alive") live.push(session);
    else {
      const group = state === "current" && row.liveness.state === "exited" ? ended : uncertain;
      for (const { id } of agents) group.add(id);
    }
  }
  return { live: turnModelRequests(live), uncertain, ended, complete };
}

/** One backend's census covers its own Host, including when reached over SSH.
 * A placement on another backend or an unqualified SSH Host is outside it. */
export async function readAccountSessions(backend, requestBackend, registry) {
  if (!backend.profile.expected?.capabilities?.includes("sessions.list")) return null;
  // Resting changes how we describe a missing session, never which batch to ask for.
  const resting = within(DEFAULT_SESSION_QUERY_DEADLINE_MS, (options) => readRestingAgents(backend, { ...options, requestBackend }));
  const census = await within(DEFAULT_SESSION_QUERY_DEADLINE_MS, (options) =>
    accountSessions(backend, { ...options, requestBackend, registry })).catch(() => null);
  const elsewhere = new Set(registry?.agents?.filter((agent) => placedOnHostOnly(agent) || !agentMayRunOn(agent, backend))
    .map(({ id }) => id));
  return { ...census, elsewhere, resting };
}

/** An older backend may run cloud agents without identifying them in the account list. */
function cloudAgents(backend, { cloudAgentIds }) {
  if (cloudAgentIds === undefined && !backend.profile.expected?.capabilities?.includes("agent_spawn.cloud.v1")) return new Set();
  return Array.isArray(cloudAgentIds) && cloudAgentIds.every(isDureDomainIdV1) ? new Set(cloudAgentIds) : null;
}

function liveness(id, sessions, resting, cloud) {
  if (sessions?.live?.has(id)) return true;
  if (resting.has(id)) return false;
  if (!sessions || sessions.elsewhere.has(id) || sessions.uncertain?.has(id)) return null;
  if (sessions.ended?.has(id)) return false;
  return sessions.complete && cloud && !cloud.has(id) ? false : null;
}

const rank = (agent) => agent.supersededBy ? 3 : agent.running === null ? 1 : agent.running ? 0 : 2;
const byActivity = (a, b) => rank(a) - rank(b) || (b.latestTurnAtMs ?? -1) - (a.latestTurnAtMs ?? -1);

/** Enrich only the agents of accounts list, leaving login order, aliases
 * and the shared recovery summary intact. */
export async function listAccountAgents(listings, { backend, requestBackend, runningOnly, now, sessions }) {
  const ids = new Set(listings.flatMap(({ accounts }) => accounts.flatMap(({ agents }) =>
    (agents ?? []).filter((agent) => !agent.supersededBy).map(({ agentId }) => agentId))));
  const live = Array.from(sessions?.live?.values() ?? []).filter(({ agentId }) => ids.has(agentId));
  const others = runningOnly ? [] : Array.from(ids).filter((id) => !sessions?.live?.has(id)).map((agentId) => ({ agentId }));

  // Don't let a cold provider history hold up or discard the live batch.
  let timedOut = false;
  const read = (agents, onTimeout) => !agents.length ? [] : within(TURN_DEADLINE_MS,
    (options) => readTurnModels(backend, agents, { ...options, requestBackend }), onTimeout);
  const [current, other, rests] = await Promise.all([read(live), read(others, () => { timedOut = true; }), sessions?.resting]);
  const resting = new Set(rests?.map(({ agentId }) => agentId));
  const turns = new Map([...(other ?? []), ...(current ?? [])].map(({ agentId, latestTurn }) => [agentId, latestTurn]));
  const nowMs = now();
  const unknown = new Set();
  for (const { accounts, result } of listings) {
    const cloud = cloudAgents(backend, result);
    for (const account of accounts) {
      if (!account.agents?.length) continue;
      account.agents = account.agents.map((agent) => {
        if (agent.supersededBy) {
          return { ...agent, running: false, latestTurnAtMs: null, latestTurnAgeMs: null, model: null };
        }
        const running = liveness(agent.agentId, sessions, resting, cloud);
        if (running === null) unknown.add(agent.agentId);
        const turn = turns.get(agent.agentId);
        const latestTurnAtMs = turn?.atMs ?? null;
        return { ...agent, running, latestTurnAtMs,
          latestTurnAgeMs: latestTurnAtMs === null ? null : Math.max(0, nowMs - latestTurnAtMs),
          model: turn?.model ?? null };
      }).filter((agent) => !runningOnly || agent.running).sort(byActivity);
    }
  }
  return { unknown: unknown.size, timedOut };
}
