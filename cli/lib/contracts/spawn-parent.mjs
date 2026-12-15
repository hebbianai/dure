/**
 * Who started a Run, as a backend records it: the exact agent Session, an
 * Agent without a terminal Session of its own, or an agent on a computer
 * that started it over its backend profile.
 */
import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { exactKeys, record } from "./wire-validation.mjs";

/** The exact agent Session that started a Run. */
export function validSpawnParent(value) {
  return (
    exactKeys(value, ["sessionId", "workspaceId"]) &&
    isDureDomainIdV1(value.sessionId) &&
    isDureDomainIdV1(value.workspaceId)
  );
}

/** The Agent that started a Run when it has no terminal Session of its own
 * (a Chat agent). */
export function validSpawnParentAgent(value) {
  return exactKeys(value, ["agentId"]) && isDureDomainIdV1(value.agentId);
}

/** The agent on a computer that started a Run over its backend profile
 * (`client_outbox.v1`, #1799): that computer's outbox ID and its own Agent
 * ID. The backend that records it leaves the Run's results for that agent,
 * and the Run's agent sends to that computer, or to that agent with
 * `dure send --to-client --parent`. */
export function validSpawnParentClient(value) {
  return exactKeys(value, ["clientId", "agentId"]) &&
    typeof value.clientId === "string" && /^[a-z0-9-]{16,64}$/.test(value.clientId) &&
    isDureDomainIdV1(value.agentId);
}

const RECORDED_PARENTS = Object.freeze({
  parent: validSpawnParent,
  parentAgent: validSpawnParentAgent,
  parentClient: validSpawnParentClient,
});

/** The parent fields a Run's request records, each valid where present. */
export function validRecordedSpawnParents(value) {
  return Object.entries(RECORDED_PARENTS)
    .every(([key, valid]) => value[key] === undefined || valid(value[key]));
}

/** A Run's parent in the preview fields the backend reads: an agent on a
 * computer that uses the backend as `parentClient`; a claim as itself where
 * the backend records claims (`recordsClaims`), otherwise as the parent an
 * older backend records it as. */
export function spawnParentRequestFields(parent, recordsClaims) {
  if (parent === undefined) return {};
  if (validSpawnParentClient(parent)) return { parentClient: parent };
  return recordsClaims ? { parentClaim: parent } : spawnParentFields(reportedSpawnParent(parent));
}

/** A Run's recorded parent — an exact Session or an Agent — in the request
 * field the backend records it under. */
export function spawnParentFields(parent) {
  if (parent === undefined) return {};
  return validSpawnParentAgent(parent) ? { parentAgent: parent } : { parent };
}

/** What a caller knows about the agent starting a Run (a parent claim): its
 * Agent, the exact Session it runs in, or both. */
export function validSpawnParentClaim(value) {
  return record(value) &&
    (value.agentId !== undefined || value.session !== undefined) &&
    Object.keys(value).every((key) => ["agentId", "session"].includes(key)) &&
    (value.agentId === undefined || isDureDomainIdV1(value.agentId)) &&
    (value.session === undefined || validSpawnParent(value.session));
}

/** A claim as the plain parent fields record it: the Session when it names
 * one, otherwise the Agent. A backend without
 * agent_spawn.parent_claim.v1 records this. */
export function reportedSpawnParent(claim) {
  return claim.session ?? { agentId: claim.agentId };
}
