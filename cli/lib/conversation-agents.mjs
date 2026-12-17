import { randomUUID } from "node:crypto";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { exactKeys } from "./contracts/wire-validation.mjs";

export const CONVERSATION_RESOLVE_CAPABILITY = "agent_runtime.conversation.resolve.v1";
const MAX_AGENTS = 8;

const agentList = ({ agents, complete } = {}) => typeof complete === "boolean" && Array.isArray(agents) &&
  agents.length <= MAX_AGENTS && agents.every((agent) => exactKeys(agent, ["agentId", "ended"]) &&
    isDureDomainIdV1(agent.agentId) && typeof agent.ended === "boolean");

/** The Agents on this backend whose current conversation is exactly this one,
 * as `{ agents: [{ agentId, ended }], complete }`, or null when the backend
 * cannot say. `ended` is true for one stopped through Dure; only its Host says
 * whether another one's session exited. With `folder`, a project ID and
 * optionally a worktree of it, `unrecorded` lists the same way the Agents that
 * worked there and whose conversation was never recorded, so one of them may
 * have this one, and counts those that worked `elsewhere`. */
export async function conversationAgents({ providerId, conversationId, folder, backend, requestBackend }) {
  if (!backend.profile.expected?.capabilities?.includes(CONVERSATION_RESOLVE_CAPABILITY)) return null;
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: CONVERSATION_RESOLVE_CAPABILITY,
      requiredCapabilities: [CONVERSATION_RESOLVE_CAPABILITY],
      body: { schemaVersion: 1, providerId, providerConversationRef: conversationId, ...(folder ? { folder } : {}) },
    }, backend.transportOptions);
  } catch (error) {
    if (error?.code === "backend_transport_capability_missing") return null;
    throw error;
  }
  const found = response.result ?? {};
  if (found.schemaVersion !== 1 || !agentList(found) ||
      (folder && (!agentList(found.unrecorded) || !Number.isSafeInteger(found.unrecorded.elsewhere)))) {
    throw Object.assign(new Error("The backend returned an invalid conversation lookup."), { code: "runs_response_invalid" });
  }
  return { agents: found.agents, complete: found.complete, ...(folder ? { unrecorded: found.unrecorded } : {}) };
}
