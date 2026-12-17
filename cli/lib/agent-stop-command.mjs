import { randomUUID } from "node:crypto";
import { collectAgentRemoval, formatAgentRemovalReport, parseAgentEndOptions } from "./agent-remove-command.mjs";
import { describeAgentStake, readAgentStake } from "./agent-stake.mjs";
import { backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, agentPlacement, matchingAgents } from "./client-registry.mjs";
import { exactKeys } from "./contracts/wire-validation.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { inspectAgentRuntime, resolveRunAgent } from "./run-agent-selection.mjs";

/** The month from which a plain `dure stop` keeps the Agent (#2424). */
const STOP_KEEPS_AGENT_FROM = "2027-01";
const FROM_MONTH = new Intl.DateTimeFormat("en", { month: "long", year: "numeric", timeZone: "UTC" })
  .format(new Date(`${STOP_KEEPS_AGENT_FROM}-01T00:00:00Z`));
const STOP_OPERATION = "agent_runtime.stop";

export const AGENT_STOP_HELP = `Usage:
  dure stop <agent-name-or-id> --keep [--target-panel-id ID] [--backend ID] [--json]
  dure stop <agent-name-or-id> [--target-panel-id ID] [--backend ID] --yes [--json]
  dure hmux stop --name <agent-name-or-id> [--keep] [--target-panel-id ID] [--backend ID] [--yes] [--json]

With --keep, end one Agent's session and keep the Agent: its name, manager, children,
unread Messages and goal. It is listed under Ended until someone removes it, and
dure runs resume AGENT --confirm-restart starts it again on the same conversation. Its
children go on, and their results wait in its inbox. Its worktree stays registered to
it, so reclaiming the worktree needs dure remove AGENT first.
Without --keep, this still removes the Agent, as dure remove does. From ${FROM_MONTH},
dure stop keeps the Agent. Use dure remove to remove one; it takes the same options
and returns the same receipt. Until then a plain stop is refused for an Agent that
manages others, has an open goal or has unread Messages, and says which.
To change an Agent's account, use dure runs switch-account AGENT --account ACCOUNT,
and don't stop it first.
Use project/name for ambiguous names. --backend selects the backend that runs the Agent
when the app's Agent list doesn't place it.
JSON uses dure.agent-stop/v1; a plain stop carries the change as notice. Exit 0 means
stopped; exit 1 means refused or failed.`;

export const parseAgentStopCommand = (args) =>
  parseAgentEndOptions(args, { command: "stop", help: AGENT_STOP_HELP, flags: { "--keep": "keep" } });

const NOTICE = { code: "agent_stop_will_keep_agent", month: STOP_KEEPS_AGENT_FROM,
  message: `From ${FROM_MONTH}, dure stop keeps the Agent. Use dure remove to remove it.` };

const refusal = (code, message, details) => Object.assign(new Error(message), { code, ...details });

/** The one Agent in the app's list that a selector means, undefined when the
 * list names none, and the backend to ask: the one the list places it on,
 * unless --backend names one. Throws when the list leaves open which Agent a
 * name means, or places the Agent somewhere else than --backend. */
function listedTarget({ selector, targetPanelId, registry, backendId, retry }) {
  const inPane = targetPanelId && new Set(matchingAgents(registry, targetPanelId).map((agent) => agent.id));
  const listed = matchingAgents(registry, selector).filter((agent) => !inPane || inPane.has(agent.id));
  if (listed.length > 1) {
    const here = backendId === undefined ? listed : listed.filter((agent) => agentPlacement(agent) === backendId);
    if (here.length !== 1) {
      throw refusal("run_selector_ambiguous", `${listed.length} Agents match ${selector}. Retry with one of them:`, {
        candidates: listed.map((agent) => ({ agentId: agent.id, name: agentDisplayName(agent) ?? null,
          project: typeof agent.project === "string" ? agent.project : null,
          providerId: typeof agent.provider === "string" ? agent.provider : null, state: "not_inspected",
          retry: retry(agent.id, agentPlacement(agent) ?? backendId) })) });
    }
    return { agent: here[0], backendId };
  }
  const [agent] = listed;
  const placed = agent && agentPlacement(agent);
  if (backendId !== undefined && placed && placed !== backendId) {
    throw refusal("agent_on_other_backend", `${agentDisplayName(agent) ?? selector} runs on backend ${placed}, not ${backendId}. ` +
      `Repeat the command with --backend ${placed}.`);
  }
  return { agent, backendId: backendId ?? placed ?? undefined };
}

/** The Agent a selector names, on the backend that runs it, by its exact ID
 * from here on: a name could mean another Agent to the next reader. `agent` is
 * undefined, with the reason in `error`, when that backend knows none. */
async function stopTarget({ selector, targetPanelId, keep, registry, backendId, resolveBackend, requestBackend }) {
  const retry = (agentId, backend) => ["stop", agentId, ...(keep ? ["--keep"] : []), ...(backend ? ["--backend", backend] : []),
    ...(keep ? [] : ["--yes"])];
  const listed = listedTarget({ selector, targetPanelId, registry, backendId, retry });
  const backend = await resolveBackend(listed.backendId);
  if (!backend?.profile || backend.error) throw backend?.error ?? new Error("No backend is available.");
  const resolved = await resolveRunAgent({ selector: listed.agent?.id ?? selector, registry, backend, requestBackend,
    retry: (agentId) => retry(agentId, backend.profile.id) });
  const agent = resolved.run ?? resolved.agent;
  if (["partial", "invalid"].includes(registry?.state) && (agent?.agentId ?? listed.agent?.id) !== selector) {
    throw refusal("agent_list_incomplete", `The app's Agent list couldn't be read in full, so ${selector} may mean another ` +
      "Agent. Use its exact Agent ID, as dure ls --json lists it.");
  }
  return { backend, agent, error: resolved.error,
    id: agent?.agentId ?? listed.agent?.id, name: agent?.name ?? (listed.agent && agentDisplayName(listed.agent)) ?? selector };
}

const failureOf = (error, backend) => isBackendRequestError(error) ? backendRequestFailure(error, backend?.profile)
  : { code: error.code ?? "agent_stop_failed", message: error.message, ...(error.candidates ? { candidates: error.candidates } : {}) };

/** Ends one Agent's session and keeps the Agent, or, for a plain stop until
 * STOP_KEEPS_AGENT_FROM, removes it unless that would lose something.
 * `backendId` is the --backend given. */
export async function collectAgentStop({ selector, targetPanelId, keep = false, registry, appServer, backendId, resolveBackend,
  requestApp, requestBackend = performBackendProfileRequest }) {
  const base = { apiVersion: "dure.agent-stop/v1", ...(keep ? {} : { notice: NOTICE }) };
  const refuse = (error, details = {}) => ({ ...base, ok: false, ...details, error });
  /** The commands for this exact Agent, on the backend asked about it. */
  const commands = (id = selector, backend = backendId) => {
    const on = backend ? ["--backend", backend] : [];
    return { keep: ["stop", id, "--keep", ...on], remove: ["remove", id, ...on, "--yes"],
      resume: ["runs", "resume", id, ...on, "--confirm-restart"] };
  };
  let target;
  try {
    target = await stopTarget({ selector, targetPanelId, keep, registry, backendId, resolveBackend, requestBackend });
  } catch (error) {
    const failure = failureOf(error);
    if (keep || !isBackendRequestError(error)) return refuse(failure);
    const { resume: _resume, ...next } = commands();
    return refuse(unchecked(failure), { next });
  }
  const { backend, agent, error, id, name } = target;
  const { resume, ...next } = commands(id, backend.profile.id);
  const named = agent && { agent: { id, name } };
  if (keep) return error ? refuse(error) : keepAgent({ backend, requestBackend, base, refuse, named, next, resume });
  // Without an Agent on a backend there is nothing it could lose there; the
  // removal says what it finds.
  let stakeUnknown = false;
  if (agent) {
    try {
      const stake = await readAgentStake({ agentId: id, backend, requestBackend });
      const atStake = stake && describeAgentStake(stake);
      if (atStake) {
        return refuse({ code: "agent_stop_would_lose", message: `${name} ${atStake}. Removing it would lose ` +
          "that, so nothing was stopped." }, { ...named, stake, next });
      }
      stakeUnknown = stake === null;
    } catch (failure) {
      return refuse(unchecked(failureOf(failure, backend)), { ...named, next });
    }
  } else if (error.candidates) return refuse(error);
  else if (error.code !== "run_not_found") return refuse(unchecked(error), { next });
  // The Agent just checked, and no other, by its ID.
  return { ...await collectAgentRemoval({ selector: id ?? selector, targetPanelId, appServer, requestApp, requestBackend,
    command: "stop", resolveBackend: async () => backend }), notice: NOTICE, ...(stakeUnknown ? { stakeUnknown } : {}) };
}

/** Ends the session of an Agent that still exists. The backend answers a stop
 * of a removed Agent with the removal it recorded, which keeps nothing. */
async function keepAgent({ backend, requestBackend, base, refuse, named, next, resume }) {
  const { id, name } = named.agent;
  try {
    const { observation, error } = await inspectAgentRuntime({ backend, requestBackend }, id);
    if (error) return refuse(error, named);
    if (observation.state === "closed" && observation.closedBy === "agent_removal") {
      return refuse({ code: "agent_already_removed", message: `${name} was removed, so there is no Agent to keep. ` +
        `To continue its conversation in a new Agent, see ${dureCommandLine(resume.slice(0, -1))}.` }, named);
    }
    const { result } = await requestBackend(backend.profile, { requestId: `stop-keep-${randomUUID()}`, operation: STOP_OPERATION,
      requiredCapabilities: [STOP_OPERATION], body: { schemaVersion: 1, agentId: id } }, backend.transportOptions);
    if (!exactKeys(result, ["schemaVersion", "stopped"]) || result.schemaVersion !== 1 || result.stopped !== true) {
      return refuse({ code: "agent_stop_response_invalid", message: "The backend did not return a stop receipt. Inspect the " +
        "Agent before retrying." }, named);
    }
    return { ...base, ok: true, kept: true, ...named, next: { resume, remove: next.remove } };
  } catch (failure) {
    return refuse(failureOf(failure, backend), named);
  }
}

const unchecked = ({ code, message }) => ({ code: "agent_stop_unchecked", cause: code,
  message: `Dure couldn't check whether this Agent manages others, has an open goal or has unread messages (${message ?? code}), ` +
    "so nothing was stopped." });

const STAKE_UNKNOWN = "This backend is too old to say whether the Agent managed others, had an open goal or had unread messages.";

export function formatAgentStopReport(report, name) {
  const label = report.agent?.name ?? name;
  const command = (words) => dureCommandLine(words);
  if (report.ok && report.kept) return [`${label} stopped. The Agent is kept, with its manager, children, goal and unread messages.`,
    `Start it again: ${command(report.next.resume)}`,
    `Remove it: ${command(report.next.remove)}`].join("\n");
  if (report.next) return [`${report.error.code}: ${report.error.message}`,
    `End only its session and keep it: ${command(report.next.keep)}`,
    `Remove it anyway: ${command(report.next.remove)}`].join("\n");
  return [formatAgentRemovalReport(report, name), ...(report.stakeUnknown ? [STAKE_UNKNOWN] : []),
    ...(report.ok && report.notice ? [report.notice.message] : [])].join("\n");
}
