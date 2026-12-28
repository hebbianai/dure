// `dure runs rename` (#1978): an Agent's name in plain words, kept by the
// backend that runs it (agent_name.v1). Its Runs list it as `givenName`.
import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { isCallerAgent } from "./caller-agent.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { AGENT_NAME_CAPABILITY } from "./listed-agent-names.mjs";
import { localBackend } from "./run-parent.mjs";

// Match AgentNameInputV1 when reporting a preview or replay before the
// backend can return its kept name. Count Unicode code points.
export const MAX_AGENT_NAME_CHARS = 60;
export function initialAgentName(line) {
  const words = line.match(/\P{White_Space}+/gu)?.join(" ") ?? "";
  return [...words].slice(0, MAX_AGENT_NAME_CHARS).join("").replace(/ $/u, "");
}

/** The refusals of a rename, worded for `name`, what the Agent is called now. */
const RENAME_REFUSALS = Object.freeze({
  agent_name_named_by_person: (name) => `A person named this agent ${name}, and only a person renames it. ` +
    "Nothing was changed. Ask the person to rename it in the app or from their own terminal.",
  agent_name_agent_not_found: (name) => `The backend has no agent ${name} to rename, or it was removed. ` +
    "Nothing was changed.",
});

/** Renames the Agent `agentId`: as the agent whose shell this is, else as a
 * person. The local backend looks the shell's claim up (callerClaim); a
 * server, which can't, is told `by: "agent"`. `called` words a refusal. */
export async function requestAgentRename({ backend, requestBackend, agentId, name, called, initial = false,
  environment = process.env, loadRegistry, callerBackend }) {
  const unsupported = backendCapabilityUnsupported(backend, AGENT_NAME_CAPABILITY, "keep agent names");
  if (unsupported) return { error: unsupported };
  const local = localBackend(backend);
  const claim = callerClaim(environment);
  const caller = local ? claim : undefined;
  // A Chat claim alone can give up a person's rename privilege without a read.
  const byAgent = !local && (claim?.agentId !== undefined ||
    await isCallerAgent({ environment, loadRegistry, callerBackend, requestBackend }));
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: "agent_name.set", requiredCapabilities: [AGENT_NAME_CAPABILITY],
      body: { schemaVersion: 1, agentId, name, ...(caller ? { caller } : {}), ...(byAgent ? { by: "agent" } : {}),
        ...(initial ? { initial } : {}) },
    }, backend.transportOptions);
  } catch (error) {
    // The first version of agent_name.v1 did not accept initial names.
    if (initial && error?.details?.code === "backend_request_invalid") return { error: { code: error.details.code } };
    const refusal = RENAME_REFUSALS[error?.details?.code];
    if (!refusal) throw error;
    return { error: { code: error.details.code, message: refusal(called) } };
  }
  const result = response.result;
  // A retry can find the initial name already kept but the Agent still
  // unregistered. There is no public name to read back until it starts.
  const pending = initial && result?.changed === false && result.name === null;
  if (result?.schemaVersion !== 1 || (!pending && typeof result.name !== "string") || typeof result.changed !== "boolean") {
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
