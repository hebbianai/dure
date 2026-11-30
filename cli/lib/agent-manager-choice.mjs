import { AppControlClientError, requestAppControl } from "./app-control-client.mjs";
import { agentDisplayName } from "./client-registry.mjs";
import { registryAgent } from "./run-parent.mjs";

const AGENT_MANAGER_CHOICE_CAPABILITY = "agents.manager_choice_v1";

function invalidReceipt() {
  return new AppControlClientError(
    "client_response_invalid",
    "The app did not confirm the move; check where the Work view shows the agents before another change.",
  );
}

/** The app's receipt, checked against what was asked: every agent once, in
 * order, each with the display manager the app's relation owner reads now. */
function receiptAgents(payload, agentIds, managerChoice) {
  const receipt = payload?.managerChoice;
  const agents = receipt?.agents;
  if (receipt?.schemaVersion !== 1 || receipt.persisted !== true ||
      JSON.stringify(receipt.managerChoice) !== JSON.stringify(managerChoice) ||
      !Array.isArray(agents) || agents.length !== agentIds.length ||
      !agents.every((entry, index) => entry?.agentId === agentIds[index] &&
        typeof entry.changed === "boolean" &&
        (entry.manager === null || typeof entry.manager === "string"))) {
    throw invalidReceipt();
  }
  return agents;
}

/**
 * Put existing agents under another agent of their project in the app, or at
 * the top level: the person-made fact the Work view's Move under and Move to
 * top level record. Both sides are named as `dure run --parent` names a
 * parent, through the app's Agent list, and the app checks the choice by the
 * rule its menu offers candidates by, which keeps both on one backend. Only
 * where the app shows the agents changes: each Run record keeps the parent it
 * was started with, which `dure wait --children` and child results follow.
 */
export async function collectAgentManagerChoice({
  selectors, parent, registry, descriptor, request = requestAppControl,
}) {
  try {
    if (descriptor && !descriptor.capabilities?.includes(AGENT_MANAGER_CHOICE_CAPABILITY)) {
      throw new AppControlClientError("client_capability_missing",
        `Update the running Dure app; ${AGENT_MANAGER_CHOICE_CAPABILITY} is required.`);
    }
    const named = new Map();
    for (const selector of selectors) {
      const agent = registryAgent(selector, registry, { code: "agent" });
      named.set(agent.id, agent);
    }
    const manager = parent === undefined ? null : registryAgent(parent, registry);
    const managerChoice = manager ? { agentId: manager.id } : { topLevel: true };
    const agentIds = [...named.keys()];
    const payload = await request({
      descriptor, path: "/agents/manager-choice",
      body: { schemaVersion: 1, agentIds, managerChoice },
    });
    const nameOf = (agentId) => {
      const agent = named.get(agentId) ?? (agentId === manager?.id ? manager : undefined) ??
        registry.agents.find((candidate) => candidate.id === agentId);
      return agent ? agentDisplayName(agent) : agentId;
    };
    return {
      ok: true,
      parent: manager && { agentId: manager.id, name: nameOf(manager.id) },
      agents: receiptAgents(payload, agentIds, managerChoice).map((entry) => ({
        agentId: entry.agentId, name: nameOf(entry.agentId), changed: entry.changed,
        manager: entry.manager && { agentId: entry.manager, name: nameOf(entry.manager) },
      })),
    };
  } catch (error) {
    return { ok: false, error: { code: error?.code ?? "agent_manager_choice_failed",
      message: error instanceof Error ? error.message : String(error) } };
  }
}

export function formatAgentManagerChoice(report) {
  return [
    ...report.agents.map((agent) => `${agent.name}: ${agent.changed ? "now" : "already"} ` +
      (agent.manager ? `under ${agent.manager.name}` : "at the top level")),
    "This is where the app shows them. Each Run keeps the parent it was started with, which " +
      "dure wait --children and child results follow.",
  ].join("\n");
}
