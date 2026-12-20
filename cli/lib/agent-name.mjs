// `dure runs rename` (#1978): an Agent's name in plain words, kept by the
// backend that runs it (agent_name.v1). Its Runs list it as `givenName`.
import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { localBackend } from "./run-parent.mjs";

/** The refusals of a rename, worded for `name`, what the Agent is called now. */
const RENAME_REFUSALS = Object.freeze({
  agent_name_named_by_person: (name) => `A person named this agent ${name}, and only a person renames it. ` +
    "Nothing was changed.",
  agent_name_not_under_caller: (name) => `An agent renames only itself and the agents under it, and ${name} ` +
    "is neither. Nothing was changed. Ask the person to rename it in the app or from their own terminal.",
  agent_name_invalid: () => "A name is one line of 1 to 60 characters. Nothing was changed.",
  agent_name_agent_not_found: (name) => `The backend has no agent ${name} to rename, or it was removed. ` +
    "Nothing was changed.",
});

/** Renames the Agent `agentId`: as the agent whose shell this is (callerClaim),
 * else as a person. That shell's Session or Agent is this computer's, so a
 * server hears no claim, as for `dure runs parent`. `called` words a refusal. */
export async function requestAgentRename({ backend, requestBackend, agentId, name, called,
  environment = process.env }) {
  const unsupported = backendCapabilityUnsupported(backend, "agent_name.v1", "keep agent names");
  if (unsupported) return { error: unsupported };
  const caller = localBackend(backend) ? callerClaim(environment) : undefined;
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: "agent_name.set", requiredCapabilities: ["agent_name.v1"],
      body: { schemaVersion: 1, agentId, name, ...(caller ? { caller } : {}) },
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

export function formatAgentRename(report) {
  return report.changed
    ? `${report.name}: renamed (it was ${report.called}). Its worktree, branch and ID stay as they were.`
    : `${report.name}: already its name.`;
}
