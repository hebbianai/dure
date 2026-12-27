import { readAgentRegistryFile } from "./agent-registry-file.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { paneAgentIds, parseClientPresentation } from "./client-presentation-state.mjs";
import { beginsWith, idBeginning } from "./short-id.mjs";
import { normalizeRegistrySshHosts } from "./ssh-host-selection.mjs";

export function agentDisplayName(agent) {
  const displayName = typeof agent?.displayName === "string" ? agent.displayName.trim() : "";
  return displayName || agent.name;
}

/** Registered Agents whose Session is `sessionId`; the caller decides what
 * none or several mean. */
export function agentsInSession(registry, sessionId) {
  if (!sessionId || !Array.isArray(registry?.agents)) return [];
  return registry.agents.filter((agent) => agent.sessionId === sessionId || agent.remoteTmux === sessionId);
}

/** An Agent as `project/name`, or its name alone when it has no project. */
export function qualifiedAgentName(agent) {
  return agent.project ? `${agent.project}/${agentDisplayName(agent)}` : agentDisplayName(agent);
}

/** A name as people type it: letters in any case, any run of spaces as one.
 * The app compares names the same way (agentNameQuery.ts). */
export const agentNameKey = (name) => String(name ?? "").trim().replace(/\s+/g, " ").toLowerCase();

/** The Agents that go by `name` (agentNameKey): the app shows them under that name,
 * or they are registered under it. An ended Agent whose conversation another one
 * continues passed its name on (#2385): while that one is shown under it, the
 * ended one's registered name no longer selects it. */
function agentsCalled(agents, name) {
  const key = agentNameKey(name);
  const shown = new Set(agents.filter((agent) => agentNameKey(agentDisplayName(agent)) === key));
  const conversations = new Set([...shown].map((agent) => agent.conversationId).filter(Boolean));
  return agents.filter((agent) =>
    shown.has(agent) || (agentNameKey(agent.name) === key && !conversations.has(agent.conversationId)));
}

/** The registered Agents a query selects: an exact Agent ID, such as the
 * sender an inbox message names, before a name, project/name, Session ID, the
 * ID of a saved pane that shows the Agent, mounted in a window or not, and
 * last the beginning of an Agent or Session ID (short-id.mjs), so that a name
 * that looks like one still wins. Names select a presentation record, not
 * runtime identity or liveness. With `callerSessionId`, a name that several
 * Agents share selects the one in the caller's own project when exactly one
 * there has it, as if the caller had written project/name. The caller is the
 * one registered Agent whose Session that is; otherwise every match stays,
 * and a beginning that fits several always keeps them all. `beginnings:
 * false` leaves beginnings out, for a caller that weighs them with others. */
export function matchingAgents(registry, query, { callerSessionId, beginnings = true } = {}) {
  if (!query || !Array.isArray(registry?.agents)) return [];
  const byId = registry.agents.filter((agent) => agent.id === query);
  if (byId.length) return byId;
  // A display name can contain a slash; exact full-name matches come first.
  let matches = agentsCalled(registry.agents, query);
  if (matches.length === 0 && query.includes("/")) {
    const separator = query.indexOf("/");
    const project = query.slice(0, separator);
    const name = query.slice(separator + 1);
    matches = agentsCalled(registry.agents.filter((agent) => agent.project === project), name);
  }
  if (matches.length === 0) {
    matches = registry.agents.filter((agent) => agent.sessionId === query);
  }
  if (matches.length === 0) {
    const shown = paneAgentIds(parseClientPresentation(registry.clientPresentation), query);
    matches = registry.agents.filter((agent) => shown.has(agent.id));
  }
  if (matches.length === 0) return beginnings ? agentsByBeginning(registry, query) : [];
  // One Agent's handle and another's name: no project says which was meant.
  return severalMeanings(matches, query, agentDisplayName) ? matches
    : inCallerProject(registry, matches, callerSessionId);
}

/** Whether `word` is the handle of one of `agents` and only the name (`nameOf`)
 * of another. */
export function severalMeanings(agents, word, nameOf) {
  const key = agentNameKey(word);
  const byHandle = (agent) => agentNameKey(agent.name) === key;
  return agents.some(byHandle) && agents.some((agent) => !byHandle(agent) && agentNameKey(nameOf(agent)) === key);
}

/** What a list of candidates says of an Agent beside its name: its handle,
 * where that differs, and the backend it runs on, if its entry names one. */
export function candidateDetails(agent) {
  const backendId = agentNamedBackend(agent);
  return { ...(agent.name && agent.name !== agentDisplayName(agent) ? { handle: agent.name } : {}),
    ...(backendId ? { backendId } : {}) };
}

/** The registered Agents whose Agent or Session ID begins with `query`
 * (short-id.mjs), whatever their names are. */
export function agentsByBeginning(registry, query) {
  const beginning = Array.isArray(registry?.agents) ? idBeginning(query) : null;
  return beginning ? registry.agents.filter((agent) =>
    beginsWith(agent.id, beginning) || beginsWith(agent.sessionId, beginning)) : [];
}

/** The shortest name that selects exactly this registered Agent: its own, or
 * project/name when another Agent shares it. Undefined when neither does, so
 * the caller keeps a selector that works. */
export function agentSelector(registry, agent) {
  return [agentDisplayName(agent), qualifiedAgentName(agent)].find((name) => {
    const matches = matchingAgents(registry, name);
    return matches.length === 1 && matches[0] === agent;
  });
}

/** The ID the app's Agent list names a backend by. */
export function backendProfileId(backend) {
  return backend?.profile?.transport?.kind === "ssh" ? backend.profile.id : "local";
}

/** Why an Agent whose list entry has an interaction profile that is not a
 * whole Chat profile takes no input. */
export const INVALID_STRUCTURED_PROJECTION =
  "The structured interaction projection is invalid; refresh the selected agent.";

/** The conversation of an Agent the app's list carries as a Chat agent, as
 * the list writes it whole: `{ backendProfileId, interactionSessionId }`.
 * Null for any other Agent, and for a profile missing either ID. */
export function listedChatConversation(agent) {
  const profile = agent?.interactionProfile;
  return profile?.schemaVersion === 1 && profile.kind === "structured_protocol" &&
    isDureDomainIdV1(profile.backendProfileId) && isDureDomainIdV1(profile.interactionSessionId)
    ? { backendProfileId: profile.backendProfileId, interactionSessionId: profile.interactionSessionId } : null;
}

/** The backend profile ID the app's Agent list places an Agent on, if any. A
 * terminal Agent on a server names the backend that runs it beside the app's
 * SSH Host; an entry without one, as an older app wrote it, has only the
 * Host's ID, which may or may not name a profile. */
export function agentPlacement(agent) {
  if (agent.interactionProfile?.kind === "structured_protocol") return agent.interactionProfile.backendProfileId;
  const binding = agent.runtimeBinding;
  return binding?.source === "ssh" ? binding.backendProfileId ?? binding.hostId : binding?.hostId;
}

/** Whether the list places a terminal Agent on an SSH Host without saying
 * that a backend runs it, so its ID from agentPlacement may name none. */
export const placedOnHostOnly = (agent) => agent.interactionProfile?.kind !== "structured_protocol" &&
  agent.runtimeBinding?.source === "ssh" && agent.runtimeBinding.backendProfileId === undefined;

/** The backend to name in a command for a listed Agent, if its entry names one. */
export const agentNamedBackend = (agent) =>
  (placedOnHostOnly(agent) ? undefined : agentPlacement(agent) ?? backendProfileId());

/** Whether the app's Agent list can mean an Agent on this backend. An Agent
 * it places on none stays possible, since the backend confirms it. */
export function agentMayRunOn(agent, backend) {
  const placed = agentPlacement(agent);
  return placed === undefined || placed === null || placed === backendProfileId(backend);
}

function inCallerProject(registry, matches, callerSessionId) {
  if (matches.length < 2) return matches;
  const callers = agentsInSession(registry, callerSessionId);
  const project = callers.length === 1 ? callers[0].project : undefined;
  if (typeof project !== "string" || !project) return matches;
  const own = matches.filter((agent) => agent.project === project);
  return own.length === 1 ? own : matches;
}

/** The app's Agent list for the CLI, read through `readAgentRegistryFile`.
 * `partial` lists what could be read: a listed Agent exists, but one missing
 * from it may exist too. */
export function loadSessionClientProjection({
  registryPath,
  clientId = null,
} = {}) {
  const read = readAgentRegistryFile(registryPath);
  if (read.state !== "available" && read.state !== "partial") {
    return {
      state: read.state === "absent" ? "absent" : "invalid",
      clientId,
      updatedAtMs: null,
      agents: [],
      sshHosts: [],
      clientPresentation: null,
    };
  }
  const value = read.registry;
  return {
    state: read.state,
    clientId,
    updatedAtMs:
      Number.isSafeInteger(value.updatedAt) && value.updatedAt >= 0
        ? value.updatedAt
        : null,
    agents: value.agents,
    sshHosts: normalizeRegistrySshHosts(value.sshHosts),
    clientPresentation: value.clientPresentation ?? null,
  };
}
