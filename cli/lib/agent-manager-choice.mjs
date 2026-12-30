// Each Agent's one manager link, as the backend that runs it keeps it
// (#1288): where a person put it (`dure runs parent`, the Work view's Move
// under) and the parent its Run recorded. `dure runs parent` records the
// choice; `dure runs show` reads the link. Which of this computer's agents a
// server's agent is under, only this computer's backend knows (#2823): it is
// asked with the server's profile, and the server never is.
import { randomUUID } from "node:crypto";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { APP_BACKEND_ID } from "./app-control-location.mjs";
import { agentDisplayName, agentMayRunOn, agentNamedBackend, agentPlacement, backendProfileId } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { validSpawnParent, validSpawnParentAgent } from "./contracts/spawn-parent.mjs";
import { exactKeys, exactKeysWithOptional, record } from "./contracts/wire-validation.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { AGENT_MANAGER_CAPABILITY, LINKS_OPERATION, isDirectIdentity, listedNow } from "./listed-agent-names.mjs";
import { registryAgent } from "./run-parent.mjs";

export { AGENT_MANAGER_CAPABILITY };
export const AGENT_MANAGER_SERVERS_CAPABILITY = "agent_manager.servers.v1";
export const NOTICES_CAPABILITY = "agent_manager.notices.v1";
const CHOOSE_OPERATION = "agent_manager.choose";

/** What each of the backend's refusals means to the person who asked. */
const REFUSALS = {
  agent_manager_ambiguous_caller: "Several agents share this session. Move the worker in Work.",
  agent_manager_not_parent: "Only the worker's current parent or the person in Work can move it.",
  agent_manager_target_unrelated: "Choose an agent you started or handed work to, or the worker's starting parent.",
  agent_manager_agent_not_found: "An agent to move is not on this backend. Select the backend that runs it with --backend.",
  agent_manager_manager_not_found: "The manager is not on this backend. A manager runs on the same backend as its " +
    "agents, or, for a server's agents, on this computer and in the app's Agent list.",
  agent_manager_manager_is_moving: "An agent can't be put under itself.",
  agent_manager_manager_below:
    "The manager is below an agent being moved, which would close a loop. Move the manager out from under it first.",
  agent_manager_chain_too_long: "The manager's own managers go too deep to check for a loop.",
};

/** Why a link was not read or recorded, as the command reports it. */
class AgentManagerError extends Error {
  constructor(code, message, failure = { code, message }) {
    super(message);
    this.failure = failure;
  }
}

const keeps = (backend, capability) => backend?.profile?.expected?.capabilities?.includes(capability);

function moveRefusal({ code, parent, worker, host }) {
  const unknown = "The backend didn't record the move. Try again.";
  switch (code) {
    case "agent_manager_not_parent":
      return parent && worker ? `Only ${parent} or the person in Work can move ${worker}.` : REFUSALS[code];
    case "agent_manager_start_gone":
      if (!worker) return unknown;
      return `The agent that started ${worker} has ended, so ${worker} can't go back to it.` +
        (parent ? ` Its results still go to ${parent}.` : " It tells nobody of its results.");
    case "agent_manager_steer_pending":
      return parent && worker ? `Couldn't move ${worker} while ${parent} was receiving a message. Try again.` : unknown;
    case "agent_manager_client_link":
      return worker ? `${worker} reports to an agent on ${host || "another computer"}, so it can't move here.` : unknown;
    default:
      return REFUSALS[code];
  }
}

/** A failed request to `backend`, which the command's --backend doesn't name
 * when it is this computer's, asked about a `server`. */
function requestFailure(error, { backend, server }) {
  const refusal = moveRefusal(error?.details ?? {});
  if (refusal) return new AgentManagerError(error.details.code, refusal);
  const failure = backendRequestFailure(error, backend.profile);
  const message = server ? `This computer's backend: ${failure.message}` : failure.message;
  return new AgentManagerError(failure.code, message, { ...failure, message });
}

/** One request about Agents: to the backend that runs them, or, with the
 * profile of their `server`, to this computer's. */
async function managerRequest(operation, body, { backend, server, requestBackend }) {
  try {
    const response = await requestBackend(backend.profile, {
      requestId: randomUUID(),
      operation,
      requiredCapabilities: [operation === CHOOSE_OPERATION && "caller" in body ? NOTICES_CAPABILITY
        : server ? AGENT_MANAGER_SERVERS_CAPABILITY : AGENT_MANAGER_CAPABILITY],
      body: { schemaVersion: 1, ...(server ? { profileId: server } : {}), ...body },
    }, backend.transportOptions);
    return response?.result;
  } catch (error) {
    throw requestFailure(error, { backend, server });
  }
}

/** This computer's backend as the one to ask about the Agents of a server's
 * `backend`; undefined for Agents of its own. One that can't be asked may
 * keep a record all the same. */
async function askedHere(backend, resolveAppBackend) {
  const server = backendProfileId(backend);
  if (server === APP_BACKEND_ID || !resolveAppBackend) return undefined;
  const here = await resolveAppBackend();
  if (here.error) throw requestFailure(here.error, { backend: here, server });
  return { backend: here, server };
}

/** The Agent a selector names, as `dure run --parent` names a parent: by
 * Agent name, project/name, Session ID or Agent ID through the app's last
 * Agent list, which names agents also while the app is closed, or by an
 * exact Agent ID, which the backend confirms. `listed` says whether that
 * list holds the Agent, which the Work view needs to show it; it is left
 * out when there is no list to ask. `elsewhere` is the backend that list
 * names for it, when that is another than `backend`, which may run it all
 * the same: two profiles can reach one server. */
function namedAgent(selector, registry, backend, code, scopedBackend) {
  let agent;
  try {
    agent = registryAgent(selector, registry, { code, exactAgentId: true, backend: scopedBackend });
  } catch (error) {
    throw new AgentManagerError(error.code, error.message);
  }
  const placed = agentNamedBackend(agent);
  return { agentId: agent.id, name: agentDisplayName(agent) ?? agent.id, project: agent.project,
    here: agentPlacement(agent) === APP_BACKEND_ID, leadNotTold: agent.leadNotTold === true,
    elsewhere: agentMayRunOn(agent, backend) || placed === backend.profile.id ? undefined : placed,
    ...(registry?.state === "available" ? { listed: registry.agents.includes(agent) } : {}) };
}

/** Why the backend selected can't move these Agents: which of them the app's
 * Agent list places on another one, and what to run instead. */
function agentsNotFound(agents) {
  const code = "agent_manager_agent_not_found";
  const placed = agents.find((agent) => agent.elsewhere);
  if (!placed) return new AgentManagerError(code, REFUSALS[code]);
  const { name, elsewhere } = placed;
  return new AgentManagerError(code, `${name} runs on backend ${elsewhere}. ` +
    (agents.every((agent) => agent.elsewhere === elsewhere) ? `Repeat the command with --backend ${elsewhere}.`
      : "Move the agents of each backend in a command of their own, with --backend."));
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
 * here when the app's Agent list names both sides. A server's agents also go
 * under one of this computer's, by this computer's record alone; that list
 * doesn't say which projects are copies of one repository, so there the rule
 * is the person's. Release a local listing first for top level and back,
 * even when the server is away. The starting parent stays on the receipt.
 */
export async function collectAgentManagerChoice({ selectors, parent, runParent = false, registry, backend, environment,
  resolveAppBackend, requestBackend }) {
  const named = new Map();
  try {
    const localHere = parent !== undefined && backendProfileId(backend) !== APP_BACKEND_ID && resolveAppBackend
      ? await resolveAppBackend().catch((error) => ({ error }))
      : null;
    const inputs = [...selectors, ...(parent === undefined ? [] : [parent])];
    const allIds = inputs.every((selector) => isDirectIdentity(registry, selector));
    const now = allIds ? registry : await listedNow({
      registry,
      backends: localHere?.profile && !localHere.error ? [backend, localHere] : [backend],
      requestBackend,
    });
    for (const selector of selectors) {
      const agent = namedAgent(selector, now, backend, "agent", backend);
      named.set(agent.agentId, agent);
    }
    const manager = parent === undefined ? null : namedAgent(parent, now, backend, "manager");
    const here = localHere
      ? (localHere.error
        ? (() => { throw requestFailure(localHere.error, { backend: localHere, server: backendProfileId(backend) }); })()
        : { backend: localHere, server: backendProfileId(backend) })
      : await askedHere(backend, resolveAppBackend);
    const managerHere = here !== undefined && manager?.here === true;
    const moving = [...named.values()];
    if (managerHere && moving.some((agent) => agent.here)) throw agentsNotFound(moving);
    // The Work view offers only a manager of the agents' own project; the
    // app's Agent list names the projects when it names both sides.
    if (!managerHere && manager?.project &&
      moving.some((agent) => agent.project && agent.project !== manager.project)) {
      // Projects differ between computers, so where the agents run comes first.
      if (moving.some((agent) => agent.elsewhere)) throw agentsNotFound(moving);
      throw new AgentManagerError("manager_other_project",
        "The manager works in another project. An agent goes only under another agent of its project.");
    }
    const managerChoice = manager ? { agentId: manager.agentId } : runParent ? { runParent: true } : { topLevel: true };
    const agentIds = [...named.keys()];
    const own = [{ backend }, managerChoice];
    const letGo = [here, { runParent: true }];
    const both = manager ? [own, letGo] : [letGo, own];
    const changed = new Set();
    const quiet = new Set();
    const retained = new Map();
    const caller = callerClaim(environment);
    const listing = new Map();
    // A claim from this computer cannot identify a caller on the server.
    const across = managerHere || (caller && backend.profile.transport?.kind !== "local");
    for (const [asked, choice] of managerHere ? [[here, managerChoice]] : here ? both : [own]) {
      const capability = asked.server ? AGENT_MANAGER_SERVERS_CAPABILITY : AGENT_MANAGER_CAPABILITY;
      if (!keeps(asked.backend, capability)) {
        // One that predates the record has none to let go of.
        if (here && choice.runParent) {
          if (choice === managerChoice) for (const id of agentIds) listing.set(id, "update");
          continue;
        }
        throw new AgentManagerError("backend_capability_missing",
          `Backend ${asked.backend.profile.id} can't record where agents go (${capability}). ` +
            `${backendUpdateAdvice(asked.backend.profile)}.`);
      }
      const move = choice === managerChoice;
      const route = move && !across && keeps(asked.backend, NOTICES_CAPABILITY);
      if (move && !route && !choice.topLevel) {
        for (const id of agentIds) listing.set(id, across ? "unchanged" : "update");
      }
      const result = await managerRequest(CHOOSE_OPERATION,
        { agentIds, managerChoice: choice, ...(route ? { caller } : {}) }, { ...asked, requestBackend });
      const entries = receiptAgents(result, agentIds, choice);
      for (const entry of entries) if (entry.changed) changed.add(entry.agentId);
      if (!move) continue;
      for (const id of result?.listingOnly ?? []) listing.set(id, "unsent");
      for (const id of result?.unchangedResults ?? []) listing.set(id, "unchanged");
      for (const id of result?.leadsNotTold ?? []) quiet.add(id);
      for (const entry of entries) {
        // The local link knows its recipient. Only the server reports the worker's policy.
        if (managerHere && named.get(entry.agentId)?.leadNotTold) listing.set(entry.agentId, "unsent");
        if (listing.get(entry.agentId) === "unsent" || (choice.topLevel && quiet.has(entry.agentId))) continue;
        const agentId = result.noticeParents?.[entry.agentId];
        if (!isDureDomainIdV1(agentId) || agentId === entry.agentId) continue;
        const reported = result.names?.[agentId];
        const listed = now?.agents?.find((agent) => agent.id === agentId);
        const name = typeof reported === "string" && reported.trim() && reported !== agentId
          ? reported : listed && agentDisplayName(listed);
        retained.set(entry.agentId, { agentId, name: name || agentId });
      }
    }
    const shown = (agent) => agent && { agentId: agent.agentId, name: agent.name,
      ...(agent.listed === undefined ? {} : { listed: agent.listed }) };
    return {
      ok: true,
      managerChoice,
      parent: shown(manager),
      ...([...listing.values()].includes("update") ? {
        updateHost: backend.profile.transport?.kind === "local" ? "this computer"
          : backend.profile.transport?.host || backend.profile.id,
      } : {}),
      ...(quiet.size ? { leadsNotTold: [...quiet] } : {}),
      agents: agentIds.map((id) => ({ ...shown(named.get(id)), changed: changed.has(id), manager: shown(manager),
        ...(listing.has(id) ? { listingOnly: listing.get(id) } : {}),
        ...(retained.has(id) ? { noticeParent: retained.get(id) } : {}) })),
    };
  } catch (error) {
    if (!(error instanceof AgentManagerError)) throw error;
    const notFound = error.failure.code === "agent_manager_agent_not_found";
    return { ok: false, error: (notFound ? agentsNotFound([...named.values()]) : error).failure };
  }
}

function placement(agent, choice) {
  if (choice?.topLevel) {
    const still = !agent.listingOnly && agent.noticeParent ? ` Its results still go to ${agent.noticeParent.name}.` : "";
    return `${agent.name} is at the top level now.${still}`;
  }
  const where = agent.manager ? `under ${agent.manager.name}` : "back under the parent its Run recorded";
  return `${agent.name}: ${agent.changed ? "now" : "already"} ${where}`;
}

export function formatAgentManagerChoice(report) {
  return [
    ...report.agents.map((agent) => placement(agent, report.managerChoice)),
    ...report.agents.flatMap(({ name, agentId, manager, listingOnly, noticeParent }) => {
      if (listingOnly) {
        const lead = noticeParent?.name !== noticeParent?.agentId && noticeParent?.name;
        const why = listingOnly === "update" ? `Update Dure on ${report.updateHost} so its results follow the move.`
          : listingOnly === "unsent" ? "It tells nobody of its results."
            : noticeParent ? `Its results still go to ${lead || "the agent that started it"}.`
              : "Its results don't follow the move.";
        return [`${name} moved in the list only. ${why}`];
      }
      if (report.managerChoice?.topLevel || !report.leadsNotTold?.includes(agentId)) return [];
      const lead = noticeParent?.name ?? manager?.name;
      return [`${name} moved. Its notices are off, so ${lead ?? "the starting parent"} won't hear from it.`];
    }),
    ...(report.managerChoice?.topLevel || report.agents.some((agent) => agent.listingOnly || report.leadsNotTold?.includes(agent.agentId))
      ? [] : ["Child results and dure wait --children follow the new parent."]),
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
 * read the Agent's Run record now. What this computer records of a server's
 * Agent stands over what the server says.
 */
async function readAgentManagerLink({ agentId, backend, resolveAppBackend, requestBackend }) {
  const read = async (asked) => answeredLink(
    await managerRequest(LINKS_OPERATION, { agentIds: [agentId] }, { ...asked, requestBackend }), agentId);
  const own = keeps(backend, AGENT_MANAGER_CAPABILITY) ? await read({ backend }) : undefined;
  const here = await askedHere(backend, resolveAppBackend);
  return keeps(here?.backend, AGENT_MANAGER_SERVERS_CAPABILITY) ? { ...own, ...await read(here) } : own;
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
export async function collectAgentManager({ agentId, backend, resolveAppBackend, requestBackend, named }) {
  let managerLink;
  try {
    managerLink = await readAgentManagerLink({ agentId, backend, resolveAppBackend, requestBackend });
  } catch (error) {
    if (!(error instanceof AgentManagerError)) throw error;
    return { managerLinkError: error.failure };
  }
  if (!managerLink) return {};
  const manager = currentAgentManager(managerLink);
  return { managerLink, manager: manager?.agentId ? named(manager) : manager };
}

/** The line `dure runs show` prints for collectAgentManager's facts, if any,
 * naming a shell's Session as `show` gives the lines beside it (#2924). */
export function formatAgentManager({ managerLink, manager, managerLinkError }, show) {
  if (managerLinkError) return [`Manager: not read now (${managerLinkError.remoteCode ?? managerLinkError.code})`];
  if (!managerLink) return [];
  const { managerChoice } = managerLink;
  if (manager?.agentId) {
    return [`Manager: ${manager.selector ?? manager.agentId}, ` +
      (managerChoice?.agentId ? "where a person put it" : "the parent its Run recorded")];
  }
  if (manager) return [`Manager: the shell in Session ${show(manager.sessionId)} --workspace ${show(manager.workspaceId)}`];
  return [managerChoice?.topLevel ? "Manager: none; a person put it at the top level" : "Manager: none"];
}
