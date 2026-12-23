// `dure runs rename` (#1978): an Agent's name in plain words, kept by the
// backend that runs it (agent_name.v1). Its Runs list it as `givenName`.
import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { callerAgent } from "./caller-agent.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { localBackend } from "./run-parent.mjs";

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
export async function requestAgentRename({ backend, requestBackend, agentId, name, called,
  environment = process.env, loadRegistry, callerBackend }) {
  const unsupported = backendCapabilityUnsupported(backend, "agent_name.v1", "keep agent names");
  if (unsupported) return { error: unsupported };
  const local = localBackend(backend);
  const caller = local ? callerClaim(environment) : undefined;
  const byAgent = !local && await agentAsks({ environment, loadRegistry, callerBackend, requestBackend });
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: "agent_name.set", requiredCapabilities: ["agent_name.v1"],
      body: { schemaVersion: 1, agentId, name, ...(caller ? { caller } : {}), ...(byAgent ? { by: "agent" } : {}) },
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

/** Gives a started Agent its `--name` again, as whoever ran the command: with
 * `--parent` the backend takes the parent for the one who named it, and a
 * person's name is only a person's to change (#3745). Resolves to what to tell
 * them when that wasn't recorded; the Agent runs under the name all the same. */
export async function claimStartName({ backend, requestBackend, agentId, name, environment }) {
  if (!backend.profile.expected?.capabilities?.includes("agent_name.v1")) return undefined;
  try {
    const { error } = await requestAgentRename({ backend, requestBackend, agentId, name, called: name, environment,
      loadRegistry: () => undefined });
    if (!error) return undefined;
  } catch {
    // Said below: the start itself succeeded.
  }
  return `The agent started, but the backend did not record who named it, so another agent can rename it. ` +
    `To keep the name, run ${dureCommandLine(["runs", "rename", agentId, name])}.`;
}

export function formatAgentRename(report) {
  return report.changed
    ? `${report.name}: renamed (it was ${report.called}). Its worktree, branch and ID stay as they were.`
    : `${report.name}: already its name.`;
}
