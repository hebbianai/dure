// The Agent of the app's list that a command which needs a running one means
// (#4028): send, send-keys and read, and enter and logs among listed ones.
import { listedAgentBackend } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, agentMayRunOn, matchingAgents, severalMeanings } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import {
  ambiguousSelectionText, calledNow, goesBy, isGone, listRunRecords, listedAgentsAmbiguity, placeRuns,
  responseAmbiguity, runtimeReader, runtimeStateLabel, severalAgents, uncheckedName,
} from "./run-agent-selection.mjs";
import { runningAgents, runsNow, withSessions } from "./running-agents.mjs";

/** The word an Agent of the app's list goes by in `selector`: the selector, or
 * what follows its project; null when the list selected it by an ID or pane. */
function listedWord(agent, selector) {
  const listed = { name: agent.name, givenName: agentDisplayName(agent) };
  const inProject = selector.startsWith(`${agent.project}/`) ? selector.slice(agent.project.length + 1) : null;
  return [selector, inProject].find((word) => word && goesBy(listed, word)) ?? null;
}

/** The listed `agents` of one backend and the other Agents its Run records
 * have by `word`, placed, with `listed` on the first. Without a word that can
 * be a handle, or where the records can't be read (`unread`), only the listed.
 * One that stands `alone` has nothing to be weighed with, and isn't inspected. */
async function liveCandidates(agents, word, scope, { alone, includeStopped }) {
  let page;
  let unread = false;
  if (word && isDureDomainIdV1(word)) {
    const records = await listRunRecords({ ...scope, selector: word }).catch((error) => ({ error }));
    unread = Boolean(records.error);
    page = records.page;
  }
  const runs = page?.runs ?? [];
  const entries = [...agents.map((agent) => ({ ...runs.find((entry) => entry.agentId === agent.id), ...agent,
    agentId: agent.id, givenName: agentDisplayName(agent), projectId: undefined, listed: agent })),
  ...runs.filter((entry) => !agents.some((agent) => agent.id === entry.agentId))];
  if (alone && entries.length === 1) return { unread, placed: [{ entry: entries[0] }] };
  const placed = (await placeRuns(entries, runtimeReader(scope))).map((run) => {
    // The app itself runs a listed Agent its backend has no runtime for.
    const { sessionId, workspaceId } = run.entry.listed?.runtimeBinding ?? {};
    const own = run.observation?.state === "unmanaged" && run.entry.listed;
    return own ? { ...run, own: true, ...(sessionId && workspaceId ? { session: { sessionId, workspaceId } } : {}) } : run;
  });
  if (includeStopped && word) return { unread, placed, page };
  const here = placed.filter((run) => run.entry.listed || !isGone(run));
  return { unread, placed: here.length > 1 ? await withSessions(here, scope) : here };
}

/** The Agent of the app's list a `selector` means for a command that needs a
 * running one, weighed with the other Agents of that name its backend has:
 * `{ agent }`; `{}` when the list has none, or only ones that don't run while
 * a backend where the command `reaches` unlisted Agents runs another (for
 * project/name, one of the same project); or `{ error }`. Several that run are
 * refused, naming only those, except that a listed one wins over an unlisted
 * one of another project. A listed one that can't be read may run, so it
 * counts as one that does, though not over another that is shown running; an
 * unlisted one stands against no listed one. With `strict`, for what can't be
 * taken back, nothing is chosen while any of them can't be read. When none
 * runs, the list decides, as it always does with `listedOnly`, for a command
 * that takes no other Agent. With `includeStopped`, the Run records and the
 * list are weighed together even when a Session has ended. */
export async function chooseLiveAgent({ selector, registry, callerSessionId, retry, strict = false, listedOnly = false,
  includeStopped = false,
  reaches = (backend) => backend.profile.transport?.kind !== "ssh",
  backendOf = listedAgentBackend, requestBackend = performBackendProfileRequest }) {
  const agents = matchingAgents(registry, selector, { callerSessionId });
  if (agents.length === 0) return {};
  const word = listedOnly || [agents[0].id, agents[0].sessionId].includes(selector) ? null : listedWord(agents[0], selector);
  const alone = agents.length === 1;
  if (alone && !word) return { agent: agents[0] };
  const groups = new Map();
  const unplaced = [];
  let unread = false;
  for (const agent of agents) {
    const backend = await Promise.resolve(backendOf(agent)).catch(() => null);
    if (!backend?.profile || backend.error || !agentMayRunOn(agent, backend)) {
      unread = true;
      unplaced.push({ entry: { ...agent, agentId: agent.id, givenName: agentDisplayName(agent), projectId: undefined, listed: agent },
        state: runtimeStateLabel() });
    } else groups.set(backend.profile.id, { backend, here: [...groups.get(backend.profile.id)?.here ?? [], agent] });
  }
  const pools = await Promise.all([...groups.values()].map(async ({ backend, here }) =>
    ({ backend, ...await liveCandidates(here, word, { backend, requestBackend }, { alone, includeStopped }) })));
  unread ||= pools.some((pool) => pool.unread);
  if (strict && unread && alone) return { error: uncheckedName(agents[0], word, retry) };
  const placed = [...pools.flatMap(({ backend, placed: runs }) => runs.map((run) => ({ ...run, backend }))), ...unplaced];
  if (placed.some(({ entry }) => !entry.listed && [entry.agentId, entry.operationId].includes(selector))) return {};
  if (includeStopped && word && placed.length > 1) {
    const partial = pools.find(({ page }) => page?.nextCursor);
    if (partial) return { error: responseAmbiguity({ selector, name: word, placed, retry, page: partial.page }) };
    // A project/name still excludes Agents known to be in another project.
    const projects = new Set(placed.filter(({ entry }) => entry.listed).map((run) => run.projectId));
    const here = placed.filter((run) => word === selector || !run.projectId || projects.has(undefined) || projects.has(run.projectId));
    // Never rank one backend's Agents against another's. Grouping by
    // backend can move an unreachable Agent to the end of the app's list.
    const matches = pools.length === 1 && !unplaced.length
      ? await runningAgents(here, { backend: pools[0].backend, requestBackend }, { includeStopped })
      : here.sort((a, b) => agents.indexOf(a.entry.listed) - agents.indexOf(b.entry.listed));
    if (matches.length > 1) return { error: responseAmbiguity({ selector, name: word, placed: matches, retry }) };
    return matches[0]?.entry.listed ? { agent: matches[0].entry.listed } : {};
  }
  const mayRun = placed.filter((run) => !run.observation || (run.own ? !run.silent : runsNow(run)));
  const listed = mayRun.filter(({ entry }) => entry.listed);
  const others = mayRun.filter(({ entry }) => !entry.listed);
  const chosen = listed.length ? listed : placed.filter(({ entry }) => entry.listed);
  const sameProject = (run) => chosen.some(({ projectId }) => projectId && projectId === run.projectId);
  if (listed.length === 0 && others.some((run) => run.observation && reaches(run.backend) &&
    (word === selector || sameProject(run)))) return {};
  const elsewhere = (run) => run.projectId && chosen.every(({ projectId }) => projectId && projectId !== run.projectId);
  const clashes = (run) => severalMeanings([...chosen, run].map(({ entry }) => entry), word ?? "", calledNow);
  const unseen = !chosen.some(({ observation }) => observation);
  const beside = (run) => (run.observation ? unseen || sameProject(run) : strict);
  const rivals = listed.length === 0 ? [] : others.filter((run) =>
    (clashes(run) ? !(word !== selector && elsewhere(run)) : beside(run)));
  if (rivals.length > 0) {
    const all = [...chosen, ...rivals];
    const clash = severalMeanings(all.map(({ entry }) => entry), word, calledNow);
    return { error: severalAgents({ selector, placed: all, backend: rivals[0].backend, retry,
      why: clash ? `: ${word} is the handle of one and the name of another` : "" }) };
  }
  const left = listed.length ? agents.filter((agent) => listed.some(({ entry }) => entry.listed === agent)) : agents;
  if (strict && unseen && placed.length > 1 && left.length === 1) return { error: uncheckedName(left[0], word ?? selector, retry) };
  if (left.length === 1) return { agent: left[0] };
  return { error: await listedAgentsAmbiguity({ selector, registry, agents: left, retry, backendOf, requestBackend }) };
}

/** The registered Agent that a word this process gives to `dure <command>`
 * selects (chooseLiveAgent), if any. A name several projects share means the
 * calling Agent's own; `fail` refuses one that several running Agents still
 * share, listing each with its state and the command that selects only it. */
export async function callerScopedAgent(registry, selector, command, fail, options) {
  const { agent, error } = await chooseLiveAgent({ selector, registry, callerSessionId: process.env.HMUX_SESSION_ID,
    retry: (agentId) => [command, agentId], ...options });
  if (error) fail(ambiguousSelectionText(error));
  return agent;
}
