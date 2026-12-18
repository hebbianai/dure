// Each Agent's one manager link, as the backend that runs it keeps it
// (#1288): where a person put it (`dure runs parent`, the Work view's Move
// under) and the parent its Run recorded. `dure runs parent` records the
// choice; `dure runs show` reads the link.
import { randomUUID } from "node:crypto";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { agentDisplayName } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { validSpawnParent, validSpawnParentAgent } from "./contracts/spawn-parent.mjs";
import { exactKeys, exactKeysWithOptional, record } from "./contracts/wire-validation.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { registryAgent } from "./run-parent.mjs";

export const AGENT_MANAGER_CAPABILITY = "agent_manager.v1";
const CHOOSE_OPERATION = "agent_manager.choose";
const LINKS_OPERATION = "agent_manager.links";

/** What each of the backend's refusals means to the person who asked. */
const REFUSALS = {
  agent_manager_agent_not_found: "An agent to move is not on this backend. Select the backend that runs it with --backend.",
  agent_manager_manager_not_found: "The manager is not on this backend. A manager runs on the same backend as its agents.",
  agent_manager_manager_is_moving: "An agent can't be put under itself.",
  agent_manager_manager_below:
    "The manager is below an agent being moved, which would close a loop. Move the manager out from under it first.",
  agent_manager_chain_too_long: "The manager's own managers go too deep to check for a loop.",
};

class AgentManagerError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

const keepsManagerLinks = (backend) => backend?.profile?.expected?.capabilities?.includes(AGENT_MANAGER_CAPABILITY);

/** The Agent a selector names, as `dure run --parent` names a parent: by
 * Agent name, project/name, Session ID or Agent ID through the app's last
 * Agent list, which names agents also while the app is closed, or by an
 * exact Agent ID, which the backend confirms. `listed` says whether that
 * list holds the Agent, which the Work view needs to show it; it is left
 * out when there is no list to ask. */
function namedAgent(selector, registry, code) {
  let agent;
  try {
    agent = registryAgent(selector, registry, { code, exactAgentId: true });
  } catch (error) {
    throw new AgentManagerError(error.code, error.message);
  }
  return { agentId: agent.id, name: agentDisplayName(agent) ?? agent.id, project: agent.project,
    ...(registry?.state === "available" ? { listed: registry.agents.includes(agent) } : {}) };
}

/** The backend's receipt, checked against what was asked: every agent once,
 * in order, with whether its choice changed. */
function receiptAgents(result, agentIds, managerChoice) {
  const agents = result?.agents;
  if (result?.schemaVersion !== 1 || JSON.stringify(result.managerChoice) !== JSON.stringify(managerChoice) ||
      !Array.isArray(agents) || agents.length !== agentIds.length ||
      !agents.every((entry, index) => entry?.agentId === agentIds[index] && typeof entry.changed === "boolean")) {
    throw new AgentManagerError("agent_manager_response_invalid",
      "The backend did not confirm the move; check where the Work view shows the agents before another change.");
  }
  return agents;
}

/**
 * Put existing agents under another agent of their project, at the top
 * level, or back under the parent each one's Run recorded: the person's
 * choice the Work view's Move under, Move to top level and Move back record.
 * The backend holds it, so it applies while the app is closed, and the Work
 * view shows it for the agents the app's Agent list holds; the receipt marks
 * each side that list does not hold (`listed: false`). The backend checks
 * that the choice can hold; the Work view's same-project rule is checked
 * here when the app's Agent list names both sides. Each Run keeps the parent
 * it was started with.
 */
export async function collectAgentManagerChoice({ selectors, parent, runParent = false, registry, backend,
  requestBackend }) {
  try {
    if (!keepsManagerLinks(backend)) {
      throw new AgentManagerError("backend_capability_missing",
        `Backend ${backend.profile.id} can't record where agents go (${AGENT_MANAGER_CAPABILITY}). ` +
          `${backendUpdateAdvice(backend.profile)}.`);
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
      throw new AgentManagerError("manager_other_project",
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
      throw refusal ? new AgentManagerError(error.details.code, refusal) : error;
    }
    const shown = (agent) => agent && { agentId: agent.agentId, name: agent.name,
      ...(agent.listed === undefined ? {} : { listed: agent.listed }) };
    return {
      ok: true,
      managerChoice,
      parent: shown(manager),
      agents: receiptAgents(response.result, agentIds, managerChoice).map((entry) => ({
        ...shown(named.get(entry.agentId)), changed: entry.changed, manager: shown(manager),
      })),
    };
  } catch (error) {
    if (!(error instanceof AgentManagerError)) throw error;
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
    // The Work view places only the agents the app lists; the choice waits
    // in the backend until it does.
    ...[...report.agents, report.parent].filter((agent) => agent?.listed === false).map((agent) =>
      `${agent.name} is not in the app's Agent list, so the Work view shows this only once the app lists it: ` +
        `${dureCommandLine(["runs", "open", agent.agentId,
          ...(report.backendProfileId ? ["--backend", report.backendProfileId] : [])])} --space <space-id>`),
  ].join("\n");
}

/** A person's choice as the backend records it: under an Agent, at the top
 * level, or back under the Run parent. */
function validManagerChoice(value) {
  return validSpawnParentAgent(value) ||
    (exactKeys(value, ["topLevel"]) && value.topLevel === true) ||
    (exactKeys(value, ["runParent"]) && value.runParent === true);
}

/** The parent an Agent's Run recorded, as the backend reads it: an Agent, or
 * an exact Session, with the Agent bound to it when there was one. */
function validRunParent(value) {
  if (validSpawnParentAgent(value)) return true;
  const { leadAgentId, ...session } = record(value) ? value : {};
  return validSpawnParent(session) && (leadAgentId === undefined || isDureDomainIdV1(leadAgentId));
}

/** One Agent's link: at least one fact, each valid. */
function validLink(link, agentId) {
  return exactKeysWithOptional(link, ["agentId"], ["runParent", "managerChoice"]) && link.agentId === agentId &&
    (link.runParent !== undefined || link.managerChoice !== undefined) &&
    (link.runParent === undefined || validRunParent(link.runParent)) &&
    (link.managerChoice === undefined || validManagerChoice(link.managerChoice));
}

/** The backend's answer about one Agent: its link, none, or the Agent named
 * as unread. */
function answeredLink(result, agentId) {
  const { links, unread } = result ?? {};
  if (result?.schemaVersion !== 1 || !Array.isArray(links) || !Array.isArray(unread) || links.length > 1 ||
      !links.every((link) => validLink(link, agentId))) {
    throw new AgentManagerError("agent_manager_response_invalid",
      `The backend's manager link for ${agentId} is invalid.`);
  }
  if (unread.includes(agentId)) return undefined;
  const { agentId: _agent, ...link } = links[0] ?? {};
  return link;
}

/**
 * An Agent's manager link as its backend reads it now: the person's choice
 * (`managerChoice`) and the parent its Run recorded (`runParent`), each only
 * when recorded. Undefined when the backend predates manager links, or can't
 * read the Agent's Run record now.
 */
async function readAgentManagerLink({ agentId, backend, requestBackend }) {
  if (!keepsManagerLinks(backend)) return undefined;
  const response = await requestBackend(backend.profile, {
    requestId: randomUUID(),
    operation: LINKS_OPERATION,
    requiredCapabilities: [AGENT_MANAGER_CAPABILITY],
    body: { schemaVersion: 1, agentIds: [agentId] },
  }, backend.transportOptions);
  return answeredLink(response?.result, agentId);
}

/**
 * Who manages an Agent now, by the rule the backend's own readers follow
 * (`agent_manager::row_manager_of`): the Agent a person put it under;
 * nobody when a person put it at the top level; otherwise the parent its Run
 * recorded, which is that Agent or the Agent bound to its Session, else the
 * plain shell Session itself. Null when nothing manages it.
 */
function currentAgentManager({ managerChoice, runParent }) {
  if (managerChoice?.agentId) return { agentId: managerChoice.agentId };
  if (managerChoice?.topLevel || !runParent) return null;
  const agentId = runParent.agentId ?? runParent.leadAgentId;
  return agentId ? { agentId } : { sessionId: runParent.sessionId, workspaceId: runParent.workspaceId };
}

/**
 * The manager facts `dure runs show` prints beside an Agent's other facts:
 * the backend's link (`managerLink`) and who manages the Agent now
 * (`manager`, an Agent with the selector `named` gives it), or why the link
 * could not be read (`managerLinkError`), which costs only these facts.
 * Nothing from a backend that predates manager links or can't read the
 * Agent's Run record now.
 */
export async function collectAgentManager({ agentId, backend, requestBackend, named }) {
  let managerLink;
  try {
    managerLink = await readAgentManagerLink({ agentId, backend, requestBackend });
  } catch (error) {
    return { managerLinkError: error instanceof AgentManagerError ? { code: error.code, message: error.message }
      : backendRequestFailure(error, backend.profile) };
  }
  if (!managerLink) return {};
  const manager = currentAgentManager(managerLink);
  return { managerLink, manager: manager?.agentId ? named(manager) : manager };
}

/** The line `dure runs show` prints for collectAgentManager's facts, if any. */
export function formatAgentManager({ managerLink, manager, managerLinkError }) {
  if (managerLinkError) return [`Manager: not read now (${managerLinkError.remoteCode ?? managerLinkError.code})`];
  if (!managerLink) return [];
  const { managerChoice } = managerLink;
  if (manager?.agentId) {
    return [`Manager: ${manager.selector ?? manager.agentId}, ` +
      (managerChoice?.agentId ? "where a person put it" : "the parent its Run recorded")];
  }
  if (manager) return [`Manager: the shell in Session ${manager.sessionId} --workspace ${manager.workspaceId}`];
  return [managerChoice?.topLevel ? "Manager: none; a person put it at the top level" : "Manager: none"];
}
