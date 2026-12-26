// `dure runs rename` (#1978): an Agent's name in plain words, kept by the
// backend that runs it (agent_name.v1). Its Runs list it as `givenName`, and
// so does each row of `dure ls` (#2690).
import { randomUUID } from "node:crypto";
import { AGENT_MANAGER_CAPABILITY, LINKS_OPERATION } from "./agent-manager-choice.mjs";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { callerAgent } from "./caller-agent.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { localBackend } from "./run-parent.mjs";

const AGENT_NAME_CAPABILITY = "agent_name.v1";
/** The most Agents one request names; the backend refuses more. */
const MAX_NAMED_AGENTS = 128;

/** What `backend` calls each of `agentIds` that somebody named or started
 * under a name, as a Map from Agent ID to name: the names come with the
 * Agents' manager links, in one request for all of them, as the app reads
 * them. Null when the backend cannot say: none, one that predates kept names,
 * which is never asked, or a request or answer that failed. Agents past the
 * most one request names are left out. */
export async function readAgentNames(backend, agentIds, {
  requestBackend = performBackendProfileRequest, deadlineMs, signal,
} = {}) {
  const profile = backend?.profile;
  const asked = [...new Set(agentIds.filter(isDureDomainIdV1))].slice(0, MAX_NAMED_AGENTS);
  if (!profile || backend.error || asked.length === 0 ||
      ![AGENT_MANAGER_CAPABILITY, AGENT_NAME_CAPABILITY].every((capability) =>
        profile.expected?.capabilities?.includes(capability))) return null;
  try {
    const response = await requestBackend(profile, {
      requestId: randomUUID(), operation: LINKS_OPERATION, requiredCapabilities: [AGENT_MANAGER_CAPABILITY],
      body: { schemaVersion: 1, agentIds: asked },
    }, {
      ...backend.transportOptions,
      ...(deadlineMs === undefined ? {} : { deadlineMs }),
      ...(signal ? { signal } : {}),
    });
    const names = response?.result?.names;
    if (response?.result?.schemaVersion !== 1 || !record(names)) return null;
    const called = asked.filter((agentId) => names[agentId] !== undefined && names[agentId] !== null);
    return called.every((agentId) => typeof names[agentId] === "string")
      ? new Map(called.map((agentId) => [agentId, names[agentId]])) : null;
  } catch {
    return null;
  }
}

/** The refusals of a rename, worded for `name`, what the Agent is called now. */
const RENAME_REFUSALS = Object.freeze({
  agent_name_named_by_person: (name) => `A person named this agent ${name}, and only a person renames it. ` +
    "Nothing was changed. Ask the person to rename it in the app or from their own terminal.",
  agent_name_agent_not_found: (name) => `The backend has no agent ${name} to rename, or it was removed. ` +
    "Nothing was changed.",
});

/** Whether an agent of this computer asks a server, which can't look up its
 * claim: a Chat agent's tool shell, or a Session callerAgent finds an Agent
 * in or can't say about. */
async function agentAsks({ environment, loadRegistry, callerBackend, requestBackend }) {
  const claim = callerClaim(environment);
  if (!claim || claim.agentId) return Boolean(claim);
  const caller = await callerAgent({ loadRegistry, environment, callerBackend, requestBackend });
  return caller.agents.length > 0 || caller.unread !== undefined;
}

/** Renames the Agent `agentId`: as the agent whose shell this is, else as a
 * person. The local backend looks the shell's claim up (callerClaim); a
 * server, which can't, is told `by: "agent"`. `called` words a refusal. */
export async function requestAgentRename({ backend, requestBackend, agentId, name, called, initial = false,
  environment = process.env, loadRegistry, callerBackend }) {
  const unsupported = backendCapabilityUnsupported(backend, AGENT_NAME_CAPABILITY, "keep agent names");
  if (unsupported) return { error: unsupported };
  const local = localBackend(backend);
  const caller = local ? callerClaim(environment) : undefined;
  const byAgent = !local && await agentAsks({ environment, loadRegistry, callerBackend, requestBackend });
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: "agent_name.set", requiredCapabilities: [AGENT_NAME_CAPABILITY],
      body: { schemaVersion: 1, agentId, name, ...(caller ? { caller } : {}), ...(byAgent ? { by: "agent" } : {}),
        ...(initial ? { initial } : {}) },
    }, backend.transportOptions);
  } catch (error) {
    const refusal = RENAME_REFUSALS[error?.details?.code];
    if (!refusal) throw error;
    return { error: { code: error.details.code, message: refusal(called) } };
  }
  const result = response.result;
  if (result?.schemaVersion !== 1 || typeof result.name !== "string" || typeof result.changed !== "boolean") {
    throw Object.assign(new Error("The backend returned an invalid rename."), { code: "runs_response_invalid" });
  }
  return { name: result.name, changed: result.changed };
}

/** Records a person's `--name` as theirs before the planned Run starts: with
 * `--parent` the backend takes the parent for the one who named it (#3745).
 * It never replaces a name that is kept already. Where it can't be recorded, the
 * agent starts under the name all the same, as one an agent gave. So does one
 * on a server from any Dure pane, a person's too: a server can't look the pane
 * up, and an agent's name must never count as a person's. */
export async function claimPlannedName({ backend, requestBackend, agentId, name, environment = process.env }) {
  if (!localBackend(backend) && callerClaim(environment)) return;
  await requestAgentRename({ backend, requestBackend, agentId, name, called: name, environment, initial: true })
    .catch(() => {});
}

export function formatAgentRename(report) {
  return report.changed
    ? `${report.name}: renamed (it was ${report.called}). Its worktree, branch and ID stay as they were.`
    : `${report.name}: already its name.`;
}
