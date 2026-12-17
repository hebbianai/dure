import { randomUUID } from "node:crypto";
import { backendCapabilityUnsupported } from "./backend-request-failure.mjs";
import { exactKeys } from "./contracts/wire-validation.mjs";

const STAKE_CAPABILITY = "agent_runtime.stake.inspect.v1";
const GOAL_STATUSES = new Set(["active", "paused", "complete", "failed"]);
const count = (value) => Number.isSafeInteger(value) && value >= 0;

/** What removing this Agent would lose, as its backend knows it: how many
 * Agents it manages, its goal's status or null, and its unread Messages. An
 * Agent it has no record of has none of them there. Null when the backend is
 * older than this read; a failed read throws. */
export async function readAgentStake({ agentId, backend, requestBackend }) {
  if (backendCapabilityUnsupported(backend, STAKE_CAPABILITY, "")) return null;
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: STAKE_CAPABILITY, requiredCapabilities: [STAKE_CAPABILITY],
      body: { schemaVersion: 1, agentId },
    }, backend.transportOptions);
  } catch (error) {
    if (error?.code === "backend_transport_capability_missing") return null;
    if (error?.details?.code === "agent_runtime_stake_agent_not_found") return { manages: 0, goal: null, unreadMessages: 0 };
    throw error;
  }
  const stake = response.result;
  if (!exactKeys(stake, ["schemaVersion", "manages", "goal", "unreadMessages"]) || stake.schemaVersion !== 1 ||
      !count(stake.manages) || !count(stake.unreadMessages) || !(stake.goal === null || GOAL_STATUSES.has(stake.goal))) {
    throw Object.assign(new Error("The backend returned an invalid answer about what this Agent has."),
      { code: "agent_stake_response_invalid" });
  }
  const { schemaVersion: _version, ...facts } = stake;
  return facts;
}

const plural = (number, noun) => `${number} ${noun}${number === 1 ? "" : "s"}`;

/** What is at stake in words, such as "manages 6 agents and has 2 unread
 * messages", or null when removing the Agent loses none of it. A paused goal
 * is an open one. */
export function describeAgentStake({ manages, goal, unreadMessages }) {
  const has = [
    ...(["active", "paused"].includes(goal) ? [`an open goal${goal === "paused" ? " (paused)" : ""}`] : []),
    ...(unreadMessages > 0 ? [plural(unreadMessages, "unread message")] : []),
  ];
  const parts = [
    ...(manages > 0 ? [`manages ${plural(manages, "agent")}`] : []),
    ...(has.length > 0 ? [`has ${has.join(" and ")}`] : []),
  ];
  return parts.length > 0 ? parts.join(" and ") : null;
}
