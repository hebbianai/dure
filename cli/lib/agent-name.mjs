// What an Agent is called (#1978): one name in plain words, kept by the backend
// that runs it for every client (agent_name.v1). The handle its Run was started
// with, behind its worktree and branch, stays as it was and selects it too.
import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";

export const AGENT_NAME_CAPABILITY = "agent_name.v1";
/** The longest name, in characters, as the backend keeps it. */
const MAX_AGENT_NAME_CHARS = 60;
/** The most Agents one read names. */
const MAX_LISTED = 128;

const NAMERS = new Set(["person", "agent"]);

const keepsNames = (backend) => backend?.profile?.expected?.capabilities?.includes(AGENT_NAME_CAPABILITY) === true;

/** A name somebody may give: one line of 1 to MAX_AGENT_NAME_CHARS
 * characters, without the spaces around it, or null. */
export function agentNameInput(value) {
  const name = typeof value === "string" ? value.trim() : "";
  return name && [...name].length <= MAX_AGENT_NAME_CHARS && !/\p{Cc}/u.test(name) ? name : null;
}

function validName(entry) {
  return isDureDomainIdV1(entry?.agentId) && typeof entry.name === "string" && entry.name.length > 0 &&
    (entry.namedBy === undefined || NAMERS.has(entry.namedBy));
}

async function listNames({ backend, requestBackend }, body) {
  const response = await requestBackend(backend.profile, {
    requestId: randomUUID(), operation: "agent_name.list", requiredCapabilities: [AGENT_NAME_CAPABILITY],
    body: { schemaVersion: 1, ...body },
  }, backend.transportOptions);
  const names = response.result?.schemaVersion === 1 ? response.result.names : undefined;
  if (!Array.isArray(names) || names.length > MAX_LISTED || !names.every(validName)) {
    throw Object.assign(new Error("The backend returned an invalid list of agent names."),
      { code: "runs_response_invalid" });
  }
  return names;
}

/** The names somebody gave these Agents on their backend, by Agent ID. A
 * backend that keeps no names, or can't say now, gives none: a name only
 * labels what the rest of a report says. */
export async function givenAgentNames({ backend, requestBackend, agentIds }) {
  const ids = [...new Set(agentIds)].filter(isDureDomainIdV1);
  const given = new Map();
  if (!keepsNames(backend)) return given;
  try {
    for (let at = 0; at < ids.length; at += MAX_LISTED) {
      for (const entry of await listNames({ backend, requestBackend }, { agentIds: ids.slice(at, at + MAX_LISTED) })) {
        if (entry.namedBy) given.set(entry.agentId, entry.name);
      }
    }
  } catch {
    return new Map();
  }
  return given;
}

/** `entry`, an Agent or Run with its `agentId`, with the name somebody gave
 * its Agent as `displayName`, when somebody did. */
export const withGivenName = (given, entry) =>
  given.has(entry.agentId) ? { ...entry, displayName: given.get(entry.agentId) } : entry;

/** The Agents somebody gave `name` on this backend, as selection candidates.
 * None from a backend that keeps no names, for words no Agent could be
 * called, and when the backend can't say: the selector then stays unknown,
 * as it was before names. */
export async function givenNameCandidates({ selector, backend, requestBackend }) {
  const name = agentNameInput(selector);
  if (!name || !keepsNames(backend)) return [];
  try {
    return (await listNames({ backend, requestBackend }, { name }))
      .map((entry) => ({ agentId: entry.agentId, name: entry.name, project: null, providerId: null }));
  } catch {
    return [];
  }
}

/** The refusals of a rename, worded for `name`, what the Agent is called now. */
const RENAME_REFUSALS = Object.freeze({
  agent_name_named_by_person: (name) => `A person named this agent ${name}, and only a person renames it. ` +
    "Nothing was changed.",
  agent_name_not_under_caller: (name) => `An agent renames only itself and the agents under it, and ${name} ` +
    "is neither. Nothing was changed. Ask the person to rename it in the app or from their own terminal.",
  agent_name_invalid: () => `A name is one line of 1 to ${MAX_AGENT_NAME_CHARS} characters. Nothing was changed.`,
  agent_name_agent_not_found: (name) => `The backend has no agent ${name} to rename, or it was removed. ` +
    "Nothing was changed.",
});

/** Renames the Agent `agentId`, as a person or, inside an agent's own shell,
 * as that agent (callerClaim): `{ name, changed }`, or `{ error }`. `called`
 * is what the Agent is called now, for the refusal's words. */
export async function requestAgentRename({ backend, requestBackend, agentId, name, called,
  environment = process.env }) {
  const unsupported = backendCapabilityUnsupported(backend, AGENT_NAME_CAPABILITY, "keep agent names");
  if (unsupported) return { error: unsupported };
  const given = agentNameInput(name);
  if (!given) return { error: { code: "agent_name_invalid", message: RENAME_REFUSALS.agent_name_invalid() } };
  const caller = callerClaim(environment);
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: "agent_name.set", requiredCapabilities: [AGENT_NAME_CAPABILITY],
      body: { schemaVersion: 1, agentId, name: given, ...(caller ? { caller } : {}) },
    }, backend.transportOptions);
  } catch (error) {
    const refusal = RENAME_REFUSALS[error?.details?.code];
    if (!refusal) throw error;
    return { error: { code: error.details.code, message: refusal(called) } };
  }
  const result = response.result;
  if (result?.schemaVersion !== 1 || !validName(result.name) || result.name.agentId !== agentId ||
      typeof result.changed !== "boolean") {
    throw Object.assign(new Error("The backend returned an invalid rename."), { code: "runs_response_invalid" });
  }
  return { name: result.name, changed: result.changed };
}

/** A rename as text: what the Agent is called now, and what it was called. */
export function formatAgentRename(report) {
  const now = report.name.name;
  return report.changed
    ? `${now}: renamed (it was ${report.called}). Its worktree, branch and ID stay as they were.`
    : `${now}: already its name.`;
}
