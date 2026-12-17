import { randomUUID } from "node:crypto";
import { collectAgentRemoval, formatAgentRemovalReport, parseAgentEndOptions } from "./agent-remove-command.mjs";
import { describeAgentStake, readAgentStake } from "./agent-stake.mjs";
import { backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentPlacement, matchingAgents } from "./client-registry.mjs";
import { exactKeys } from "./contracts/wire-validation.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { resolveRunAgent } from "./run-agent-selection.mjs";

/** The first release whose plain `dure stop` keeps the Agent (#2424). */
export const STOP_KEEPS_AGENT_FROM = "0.2.141";
const STOP_OPERATION = "agent_runtime.stop";

export const AGENT_STOP_HELP = `Usage:
  dure stop <agent-name-or-id> --keep [--backend ID] [--json]
  dure stop <agent-name-or-id> [--target-panel-id ID] [--backend ID] --yes [--json]
  dure hmux stop --name <agent-name-or-id> [--keep] [--target-panel-id ID] [--backend ID] [--yes] [--json]

With --keep, end one Agent's session and keep the Agent: its name, manager, children,
unread Messages and goal. It is listed under Ended until someone removes it, and
dure runs resume AGENT --confirm-restart starts it again on the same conversation. Its
children go on, and their results wait in its inbox. Its worktree stays registered to
it, so reclaiming the worktree needs dure remove AGENT first.
Without --keep, this still removes the Agent, as dure remove does. From Dure
${STOP_KEEPS_AGENT_FROM} on, it keeps the Agent. Use dure remove to remove one; it takes the same
options and returns the same receipt. Until then a plain stop is refused for an Agent
that manages others, has an open goal or has unread Messages, and says which.
To change an Agent's account, use dure runs switch-account AGENT --account ACCOUNT,
and don't stop it first.
Use project/name for ambiguous names. --backend selects the backend that runs the Agent
when the app's Agent list doesn't place it.
JSON uses dure.agent-stop/v1; a plain stop carries the change as notice. Exit 0 means
stopped; exit 1 means refused or failed.`;

export const parseAgentStopCommand = (args) =>
  parseAgentEndOptions(args, { command: "stop", help: AGENT_STOP_HELP, flags: { "--keep": "keep" } });

const NOTICE = { code: "agent_stop_will_keep_agent", release: STOP_KEEPS_AGENT_FROM,
  message: `From Dure ${STOP_KEEPS_AGENT_FROM} on, dure stop keeps the Agent and ends only its session. ` +
    "Use dure remove to remove an Agent, or dure stop --keep to keep it now." };

/** The Agent a selector names, on the backend that runs it: where the app's
 * Agent list places it, unless --backend names one. */
async function stopTarget({ selector, keep, registry, resolveBackend, requestBackend }) {
  const listed = matchingAgents(registry, selector);
  const backend = await resolveBackend(listed.length === 1 ? agentPlacement(listed[0]) : undefined);
  if (!backend?.profile || backend.error) throw backend?.error ?? new Error("No backend is available.");
  const resolved = await resolveRunAgent({ selector, registry, backend, requestBackend,
    retry: (agentId) => ["stop", agentId, ...(keep ? ["--keep"] : ["--yes"]), "--backend", backend.profile.id] });
  return { backend, error: resolved.error, agent: resolved.run ?? resolved.agent };
}

const failureOf = (error, backend) => isBackendRequestError(error) ? backendRequestFailure(error, backend?.profile)
  : { code: error.code ?? "agent_stop_failed", message: error.message };

/** Ends one Agent's session and keeps the Agent, or, for a plain stop in this
 * release, removes it unless that would lose something. */
export async function collectAgentStop({ selector, targetPanelId, keep = false, registry, appServer, resolveBackend,
  requestApp, requestBackend = performBackendProfileRequest }) {
  const base = { apiVersion: "dure.agent-stop/v1", ...(keep ? {} : { notice: NOTICE }) };
  const refuse = (error, details = {}) => ({ ...base, ok: false, ...details, error });
  const next = { keep: ["stop", selector, "--keep"], remove: ["remove", selector, "--yes"] };
  let target;
  try {
    target = await stopTarget({ selector, keep, registry, resolveBackend, requestBackend });
  } catch (error) {
    return keep ? refuse(failureOf(error)) : refuse(unchecked(failureOf(error)), { next });
  }
  const { backend, agent, error } = target;
  const named = agent && { agent: { id: agent.agentId, name: agent.name ?? selector } };
  if (keep) {
    if (error) return refuse(error);
    try {
      const { result } = await requestBackend(backend.profile, { requestId: `stop-keep-${randomUUID()}`, operation: STOP_OPERATION,
        requiredCapabilities: [STOP_OPERATION], body: { schemaVersion: 1, agentId: agent.agentId } }, backend.transportOptions);
      if (!exactKeys(result, ["schemaVersion", "stopped"]) || result.schemaVersion !== 1 || result.stopped !== true) {
        return refuse({ code: "agent_stop_response_invalid", message: "The backend did not return a stop receipt. Inspect the " +
          "Agent before retrying." }, named);
      }
      return { ...base, ok: true, kept: true, ...named };
    } catch (failure) {
      return refuse(failureOf(failure, backend), named);
    }
  }
  // Without an Agent on a backend there is nothing it could lose there; the
  // removal says what it finds.
  let stakeUnknown = false;
  if (agent) {
    try {
      const stake = await readAgentStake({ agentId: agent.agentId, backend, requestBackend });
      const atStake = stake && describeAgentStake(stake);
      if (atStake) {
        return refuse({ code: "agent_stop_would_lose", message: `${agent.name ?? selector} ${atStake}. Removing it would lose ` +
          "that, so nothing was stopped." }, { ...named, stake, next });
      }
      stakeUnknown = stake === null;
    } catch (failure) {
      return refuse(unchecked(failureOf(failure, backend)), { ...named, next });
    }
  } else if (error.candidates) return refuse(error);
  else if (error.code !== "run_not_found") return refuse(unchecked(error), { next });
  return { ...await collectAgentRemoval({ selector, targetPanelId, appServer, requestApp, requestBackend, command: "stop",
    resolveBackend: async () => backend }), notice: NOTICE, ...(stakeUnknown ? { stakeUnknown } : {}) };
}

const unchecked = ({ code, message }) => ({ code: "agent_stop_unchecked", cause: code,
  message: `Dure couldn't check whether this Agent manages others, has an open goal or has unread messages (${message ?? code}), ` +
    "so nothing was stopped." });

const STAKE_UNKNOWN = "This backend is too old to say whether the Agent managed others, had an open goal or had unread messages.";

export function formatAgentStopReport(report, name) {
  const label = report.agent?.name ?? name;
  const command = (words) => dureCommandLine(words);
  if (report.ok && report.kept) return [`${label} stopped. The Agent is kept, with its manager, children, goal and unread messages.`,
    `Start it again: ${command(["runs", "resume", label, "--confirm-restart"])}`,
    `Remove it: ${command(["remove", label, "--yes"])}`].join("\n");
  if (report.next) return [`${report.error.code}: ${report.error.message}`,
    `End only its session and keep it: ${command(report.next.keep)}`,
    `Remove it anyway: ${command(report.next.remove)}`].join("\n");
  return [formatAgentRemovalReport(report, name), ...(report.stakeUnknown ? [STAKE_UNKNOWN] : []),
    ...(report.ok && report.notice ? [report.notice.message] : [])].join("\n");
}
