// Current backend-kept names for listed Agents (#2690): the single owner read
// by `dure ls` (`readAgentNames`) and every CLI command (`listedNow`).
import { randomUUID } from "node:crypto";
import { APP_BACKEND_ID } from "./app-control-location.mjs";
import { listedAgentBackend } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { paneAgentIds, parseClientPresentation } from "./client-presentation-state.mjs";
import {
  agentDisplayName, agentMayRunOn, agentNameKey, agentPlacement, matchingAgents, placedOnHostOnly,
} from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { idBeginning, shortForm } from "./short-id.mjs";

export const AGENT_MANAGER_CAPABILITY = "agent_manager.v1";
export const AGENT_NAME_CAPABILITY = "agent_name.v1";
export const LINKS_OPERATION = "agent_manager.links";
const MAX_NAMED_AGENTS = 128;
const NO_SUCH_PROFILE = new Set(["backend_profiles_selector_invalid", "backend_profiles_selection_not_found"]);
const LIVE_NAMES = Symbol("listedAgentNames");

/** Whether `backend` keeps names for its Agents and says them. */
export const keepsAgentNames = (backend) => Boolean(backend?.profile) && !backend.error &&
  [AGENT_MANAGER_CAPABILITY, AGENT_NAME_CAPABILITY].every((c) => backend.profile.expected?.capabilities?.includes(c));

/** Reads manager links and kept names from `backend` in parallel batches of
 * 128 via `agent_manager.links`, returning `{ links: Map, noticeParents: Map,
 * names: Map, unread: Set }` or null when unsupported, failed, or invalid.
 * With `profileId`, queries `agent_manager.servers.v1` on a local backend for
 * remote-server agents managed by local agents. */
export async function readAgentManagerLinks(backend, agentIds, {
  profileId, requestBackend = performBackendProfileRequest, deadlineMs, signal,
} = {}) {
  const asked = [...new Set(agentIds.filter(isDureDomainIdV1))];
  const capability = profileId ? "agent_manager.servers.v1" : AGENT_MANAGER_CAPABILITY;
  if (!backend?.profile || backend.error || !backend.profile.expected?.capabilities?.includes(capability) || asked.length === 0) {
    return null;
  }
  const batches = [];
  for (let i = 0; i < asked.length; i += MAX_NAMED_AGENTS) batches.push(asked.slice(i, i + MAX_NAMED_AGENTS));
  try {
    const opts = { ...backend.transportOptions, ...(deadlineMs === undefined ? {} : { deadlineMs }), ...(signal ? { signal } : {}) };
    const answers = await Promise.all(batches.map((ids) => requestBackend(backend.profile, {
      requestId: randomUUID(), operation: LINKS_OPERATION, requiredCapabilities: [capability],
      body: { schemaVersion: 1, ...(profileId ? { profileId } : {}), agentIds: ids },
    }, opts)));
    const links = new Map();
    const noticeParents = new Map();
    const names = new Map();
    const unread = new Set();
    let allHaveNames = true;
    for (const [index, response] of answers.entries()) {
      const result = response?.result;
      if (result?.schemaVersion !== 1 || !Array.isArray(result.unread) || !Array.isArray(result.links)) return null;
      const requested = new Set(batches[index]);
      const batchUnread = new Set();
      for (const id of result.unread) {
        if (typeof id !== "string" || !requested.has(id) || batchUnread.has(id)) return null;
        batchUnread.add(id);
        unread.add(id);
      }
      for (const entry of result.links) {
        if (!record(entry) || typeof entry.agentId !== "string" || !requested.has(entry.agentId) || batchUnread.has(entry.agentId)) {
          return null;
        }
        links.set(entry.agentId, entry);
      }
      if (record(result.noticeParents)) {
        for (const [id, parentId] of Object.entries(result.noticeParents)) {
          if (requested.has(id) && !batchUnread.has(id) && typeof parentId === "string") noticeParents.set(id, parentId);
        }
      }
      if (record(result.names)) {
        for (const [id, value] of Object.entries(result.names)) {
          if (!requested.has(id) || batchUnread.has(id) || (value !== null && typeof value !== "string")) return null;
          if (typeof value === "string") names.set(id, value);
        }
      } else {
        allHaveNames = false;
      }
    }
    return { links, noticeParents, names: allHaveNames ? names : null, unread };
  } catch {
    return null;
  }
}

/** Reads kept names from `backend` in parallel batches of 128 via
 * `agent_manager.links`, returning `{ names: Map, unread: Set }` or null when
 * the backend predates kept names, fails, or returns an invalid payload. */
export async function readAgentNames(backend, agentIds, options = {}) {
  if (!keepsAgentNames(backend)) return null;
  const result = await readAgentManagerLinks(backend, agentIds, options);
  return result?.names ? { names: result.names, unread: result.unread } : null;
}

/** The name word `agent` goes by in `selector` (plain or project/name), or
 * null when matched by exact ID, Session ID, saved pane ID or ID beginning. */
export function listedWord(agent, selector) {
  if (!agent || typeof selector !== "string" || agent.id === selector || agent.sessionId === selector) return null;
  const keys = [agent.name, agentDisplayName(agent)].map(agentNameKey).filter(Boolean);
  const inProject = agent.project && selector.startsWith(`${agent.project}/`)
    ? selector.slice(agent.project.length + 1) : null;
  return [selector, inProject].find((word) => word && keys.includes(agentNameKey(word))) ?? null;
}

/** Whether `selector` is an exact ID, whole generated ID, or saved pane ID in
 * `registry` (never selects by name and asks no backend for names). */
export function isDirectIdentity(registry, selector) {
  if (!Array.isArray(registry?.agents)) return false;
  if ((idBeginning(selector) !== null && !shortForm(selector)) ||
      registry.agents.some((agent) => agent?.id === selector || agent?.sessionId === selector)) return true;
  return paneAgentIds(parseClientPresentation(registry.clientPresentation), selector).size > 0;
}

const placementOf = (agent) => agentPlacement(agent) ?? APP_BACKEND_ID;

/** Overlays each listed Agent's backend-kept name onto `registry`. Asks every
 * distinct backend owning listed Agents (or only `backend`/`backends` when
 * scoped), honours `unread`, and is idempotent on an already-covered result. */
export async function listedNow({
  registry, selector, backend, backends, backendOf = listedAgentBackend,
  requestBackend = performBackendProfileRequest, deadlineMs, signal,
} = {}) {
  if (!Array.isArray(registry?.agents) || registry.agents.length === 0) return registry;
  if (typeof selector === "string" && isDirectIdentity(registry, selector)) return registry;
  const fixed = backend !== undefined ? [backend] : backends !== undefined ? backends.filter(Boolean) : null;
  const existing = registry[LIVE_NAMES];
  if (existing && (existing.askedAll || (fixed && fixed.every((b) => b?.profile?.id && existing.askedProfileIds.has(b.profile.id))))) {
    return registry;
  }
  const valid = registry.agents.filter((agent) => isDureDomainIdV1(agent?.id));
  if (valid.length === 0) return registry;

  const askedProfileIds = new Set(existing?.askedProfileIds ?? []);
  const namesByAgent = new Map();
  const unreadByAgent = new Set(existing?.unread ?? []);
  const unreadBackends = new Map(existing?.unreadBackends ?? []);
  const markUnread = (agents, key, source = null) => {
    for (const agent of agents) unreadByAgent.add(agent);
    if (!unreadBackends.has(key)) unreadBackends.set(key, source);
  };

  let resolvedGroups;
  if (fixed) {
    resolvedGroups = fixed.map((resolved) => ({
      key: resolved?.profile?.id ?? APP_BACKEND_ID,
      group: resolved?.profile ? valid.filter((agent) => agentMayRunOn(agent, resolved)) : valid,
      resolved,
      error: resolved?.error,
    })).filter(({ group }) => group.length > 0);
  } else {
    const groups = new Map();
    for (const agent of valid) {
      const key = placementOf(agent);
      groups.set(key, [...(groups.get(key) ?? []), agent]);
    }
    resolvedGroups = await Promise.all([...groups.entries()].map(async ([key, group]) => {
      try {
        const resolved = await backendOf(group[0]);
        return { key, group, resolved, error: resolved?.error };
      } catch (error) {
        return { key, group, resolved: null, error };
      }
    }));
  }

  const toQuery = new Map();
  for (const { key, group, resolved, error } of resolvedGroups) {
    if (!resolved?.profile || error) {
      if (!(group.every(placedOnHostOnly) && NO_SUCH_PROFILE.has(error?.code))) {
        markUnread(group, key, resolved?.profile ? resolved : null);
      }
      continue;
    }
    const id = resolved.profile.id;
    const entry = toQuery.get(id) ?? { backend: resolved, agents: [] };
    for (const agent of group) if (!entry.agents.includes(agent)) entry.agents.push(agent);
    toQuery.set(id, entry);
  }

  await Promise.all([...toQuery.entries()].map(async ([profileId, { backend: target, agents }]) => {
    askedProfileIds.add(profileId);
    if (!keepsAgentNames(target)) return;
    const result = await readAgentNames(target, agents.map((a) => a.id), { requestBackend, deadlineMs, signal });
    if (!result) return void markUnread(agents, profileId, target);
    for (const agent of agents) {
      if (result.unread.has(agent.id)) markUnread([agent], profileId, target);
      else {
        unreadByAgent.delete(agent);
        if (result.names.has(agent.id)) namesByAgent.set(agent, result.names.get(agent.id));
      }
    }
  }));

  const renamed = new Set(existing?.renamed ?? []);
  const unread = new Set();
  const agents = registry.agents.map((agent) => {
    const given = agent ? namesByAgent.get(agent) : undefined;
    const next = given !== undefined && given !== agentDisplayName(agent) ? { ...agent, displayName: given } : agent;
    if (next !== agent) renamed.add(next);
    if (unreadByAgent.has(agent)) unread.add(next);
    return next;
  });
  return {
    ...registry,
    agents,
    [LIVE_NAMES]: {
      askedAll: Boolean(existing?.askedAll || !fixed),
      askedProfileIds,
      unread,
      unreadBackends,
      renamed,
      changed: renamed.size > 0,
      original: existing?.original ?? registry,
    },
  };
}

/** The backend whose Agents' names could not be confirmed in `registry`, or
 * null when every Agent in scope was confirmed. */
export function unconfirmedNameBackend(registry, { agent, backend } = {}) {
  const meta = registry?.[LIVE_NAMES];
  if (!meta || meta.unread.size === 0) return null;
  const inScope = backend ? [...meta.unread].filter((entry) => agentMayRunOn(entry, backend)) : [...meta.unread];
  if (inScope.length === 0) return null;
  const blamed = agent && inScope.includes(agent) ? agent : inScope[0];
  const placement = backend?.profile?.id ?? placementOf(blamed);
  return { placement, backend: (backend?.profile ? backend : meta.unreadBackends.get(placement)) ?? { profile: { id: placement } } };
}

/** Whether any Agent in `registry` was renamed from the app's stale list. */
export const namesChanged = (registry) => Boolean(registry?.[LIVE_NAMES]?.changed);

/** Whether the stale list before `listedNow` had any Agent matching `selector`. */
export function staleListMatches(registry, selector) {
  const original = registry?.[LIVE_NAMES]?.original;
  return Boolean(original && original !== registry && matchingAgents(original, selector).length > 0);
}
