import { randomUUID } from "node:crypto";
import { agentDisplayName } from "./client-registry.mjs";
import { registryAgent } from "./run-parent.mjs";

export const AGENT_MANAGER_CAPABILITY = "agent_manager.v1";
const CHOOSE_OPERATION = "agent_manager.choose";

/** What each of the backend's refusals means to the person who asked. */
const REFUSALS = {
  agent_manager_agent_not_found: "An agent to move is not on this backend. Select the backend that runs it with --backend.",
  agent_manager_manager_not_found: "The manager is not on this backend. A manager runs on the same backend as its agents.",
  agent_manager_manager_is_moving: "An agent can't be put under itself.",
  agent_manager_manager_below:
    "The manager is below an agent being moved, which would close a loop. Move the manager out from under it first.",
  agent_manager_chain_too_long: "The manager's own managers go too deep to check for a loop.",
};

class ManagerChoiceError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

/** The Agent a selector names, as `dure run --parent` names a parent: by
 * Agent name, project/name, Session ID or Agent ID through the app's last
 * Agent list, which names agents also while the app is closed, or by an
 * exact Agent ID, which the backend confirms. */
function namedAgent(selector, registry, code) {
  let agent;
  try {
    agent = registryAgent(selector, registry, { code, exactAgentId: true });
  } catch (error) {
    throw new ManagerChoiceError(error.code, error.message);
  }
  return { agentId: agent.id, name: agentDisplayName(agent) ?? agent.id, project: agent.project };
}

/** The backend's receipt, checked against what was asked: every agent once,
 * in order, with whether its choice changed. */
function receiptAgents(result, agentIds, managerChoice) {
  const agents = result?.agents;
  if (result?.schemaVersion !== 1 || JSON.stringify(result.managerChoice) !== JSON.stringify(managerChoice) ||
      !Array.isArray(agents) || agents.length !== agentIds.length ||
      !agents.every((entry, index) => entry?.agentId === agentIds[index] && typeof entry.changed === "boolean")) {
    throw new ManagerChoiceError("agent_manager_response_invalid",
      "The backend did not confirm the move; check where the Work view shows the agents before another change.");
  }
  return agents;
}

/**
 * Put existing agents under another agent of their project, at the top
 * level, or back under the parent each one's Run recorded: the person's
 * choice the Work view's Move under, Move to top level and Move back record. The backend holds it, so it applies while the app is closed, and
 * the app shows it when it opens. The backend checks that the choice can
 * hold; the Work view's same-project rule is checked here when the app's
 * Agent list names both sides. Each Run keeps the parent it was started
 * with.
 */
export async function collectAgentManagerChoice({ selectors, parent, runParent = false, registry, backend,
  requestBackend }) {
  try {
    if (!backend.profile.expected?.capabilities?.includes(AGENT_MANAGER_CAPABILITY)) {
      throw new ManagerChoiceError("backend_capability_missing",
        `Backend ${backend.profile.id} can't record where agents go; update it to a Dure release with ` +
          `${AGENT_MANAGER_CAPABILITY}.`);
    }
    const named = new Map();
    for (const selector of selectors) {
      const agent = namedAgent(selector, registry, "agent");
      named.set(agent.agentId, agent);
    }
    const manager = parent === undefined ? null : namedAgent(parent, registry, "manager");
    // The Work view offers only a manager of the agents' own project; the
    // app's Agent list names the projects when it names both sides.
    if (manager?.project && [...named.values()].some((agent) => agent.project && agent.project !== manager.project)) {
      throw new ManagerChoiceError("manager_other_project",
        "The manager works in another project. An agent goes only under another agent of its project.");
    }
    const managerChoice = manager ? { agentId: manager.agentId } : runParent ? { runParent: true } : { topLevel: true };
    const agentIds = [...named.keys()];
    let response;
    try {
      response = await requestBackend(backend.profile, {
        requestId: randomUUID(),
        operation: CHOOSE_OPERATION,
        requiredCapabilities: [AGENT_MANAGER_CAPABILITY],
        body: { schemaVersion: 1, agentIds, managerChoice },
      }, backend.transportOptions);
    } catch (error) {
      const refusal = REFUSALS[error?.details?.code];
      throw refusal ? new ManagerChoiceError(error.details.code, refusal) : error;
    }
    const shown = (agent) => agent && { agentId: agent.agentId, name: agent.name };
    return {
      ok: true,
      managerChoice,
      parent: shown(manager),
      agents: receiptAgents(response.result, agentIds, managerChoice).map((entry) => ({
        ...shown(named.get(entry.agentId)), changed: entry.changed, manager: shown(manager),
      })),
    };
  } catch (error) {
    if (!(error instanceof ManagerChoiceError)) throw error;
    return { ok: false, error: { code: error.code, message: error.message } };
  }
}

const PLACED = (agent, managerChoice) => agent.manager ? `under ${agent.manager.name}`
  : managerChoice?.runParent ? "back under the parent its Run recorded" : "at the top level";

export function formatAgentManagerChoice(report) {
  return [
    ...report.agents.map((agent) => `${agent.name}: ${agent.changed ? "now" : "already"} ` +
      PLACED(agent, report.managerChoice)),
    "Each Run keeps the parent it was started with, which dure wait --children and child results follow.",
  ].join("\n");
}
