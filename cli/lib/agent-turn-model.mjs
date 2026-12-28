// The client side of a backend's `agent_runtime.turn_model.list`: the model and
// effort each Agent's latest turn ran on, as its provider recorded them, and
// what the Agent is set to (#4181). Reading them changes nothing.
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { ageAgo } from "./phrases.mjs";

const OPERATION = "agent_runtime.turn_model.list";
const CAPABILITY = "agent_runtime.turn_model.list.v1";
/** The most Agents a backend takes in one request. */
const MAX_AGENTS = 1024;

const text = (value) => typeof value === "string" && value.trim() && !/\p{Cc}/u.test(value) ? value : null;
const run = (value) => ({ model: text(value?.model), effort: text(value?.effort) });

/** One Agent's entry, or null when it does not say whose it is. */
function parseTurnModel(entry) {
  if (!isDureDomainIdV1(entry?.agentId)) return null;
  const turn = entry.latestTurn;
  return {
    agentId: entry.agentId,
    selected: run(entry.selected),
    latestTurn: turn ? { ...run(turn), atMs: Number.isSafeInteger(turn.atMs) ? turn.atMs : null } : null,
    differs: entry.differs === true,
  };
}

/** What the turns of `agents` ran on, without the Agents whose provider
 * records no model, or null when the backend cannot say, as one that predates
 * the request. Each names its `agentId`, and where the caller knows it the
 * Session it runs in and the conversation that Session's Host says it runs
 * (`running`): the backend then asks no Host. */
export async function readTurnModels(backend, agents, {
  requestBackend = performBackendProfileRequest,
  deadlineMs,
  signal,
  onTimeout,
} = {}) {
  const profile = backend?.profile;
  if (!profile || backend.error || !profile.expected?.capabilities?.includes(CAPABILITY)) return null;
  try {
    const response = await requestBackend(profile, {
      operation: OPERATION,
      body: { schemaVersion: 1, agents: agents.slice(0, MAX_AGENTS) },
      requiredCapabilities: [CAPABILITY],
    }, {
      ...backend.transportOptions,
      ...(deadlineMs === undefined ? {} : { deadlineMs }),
      ...(signal ? { signal } : {}),
    });
    const models = response?.result?.agents?.map(parseTurnModel);
    return !models || models.includes(null) ? null : models;
  } catch (error) {
    if (error?.code === "backend_transport_timeout") onTimeout?.();
    return null;
  }
}

/** The MODEL column of a listed Session: what each of its Agents' latest turn
 * ran on, and what the Agent is set to where that is another model. */
export function modelColumn({ turnModels }) {
  if (turnModels === null) return "unknown";
  return turnModels?.filter(({ latestTurn }) => latestTurn?.model).map(({ latestTurn, selected, differs }) =>
    `${latestTurn.model}${latestTurn.effort ? `/${latestTurn.effort}` : ""}${differs ? ` (set to ${selected.model})` : ""}`)
    .join(",") || "-";
}

const named = ({ model, effort }) => `${model}${effort ? `, effort ${effort}` : ""}`;

/** The lines `dure runs show` prints for one Agent's entry, if it has one. */
export function formatTurnModel(entry, nowMs) {
  if (!entry) return [];
  const { selected, latestTurn, differs } = entry;
  if (!latestTurn?.model) {
    return [`Model: ${selected.model ? `set to ${named(selected)}` : "its account's default"}; no turn found that says what it ran on`];
  }
  const when = latestTurn.atMs === null ? "latest turn" : `latest turn, ${ageAgo(nowMs - latestTurn.atMs)}`;
  return [
    `Model: ${named(latestTurn)} (${when})`,
    ...(differs ? [`Warning: the Agent is set to ${selected.model}, but its latest turn ran on ${latestTurn.model}.`] : []),
  ];
}
