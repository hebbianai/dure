import { randomUUID } from "node:crypto";
import { collectAgentRuntimeCommand } from "./agent-runtime-command.mjs";
import { listedAgentBackend } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import {
  agentDisplayName, agentMayRunOn, agentNameKey, agentNamedBackend, agentSelector, agentsByBeginning, candidateDetails,
  matchingAgents, severalMeanings,
} from "./client-registry.mjs";
import { agentRuntimeRepairTarget, agentRuntimeTerminalSession, agentRuntimeWakeTarget } from "./contracts/agent-runtime.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { listProjects } from "./project-selector.mjs";
import { backendPlace, formatRunCandidates } from "./run-candidates.mjs";
import { BOUNDED_BACKEND_SESSION_CATALOG_CAPABILITY, collectSessionQuery, sessionIdentity } from "./session-query.mjs";
import { beginsWith, idBeginning, idFits, shortForm } from "./short-id.mjs";

const MAX_INSPECTED_CANDIDATES = 8;
// A Run's Agent and operation IDs carry this many random characters.
const RUN_RANDOM_PART = 32;

const RUN_LAUNCH_STATES = new Set(["applying", "ready_to_succeed", "inspect_before_retry", "retry_required",
  "prompt_delivery_uncertain", "succeeded", "failed", "manual_intervention_required"]);

/** One page of Run records, as agent_spawn.list and agent_spawn.children
 * return them. */
export function validRunPage(value) {
  return value?.schemaVersion === 1 && Array.isArray(value.runs) && value.runs.length <= 64 &&
    (value.nextCursor === null || isDureDomainIdV1(value.nextCursor)) &&
    value.runs.every((run) => [run.agentId, run.operationId, run.name, run.providerId, run.workspaceId, run.projectId]
      .every(isDureDomainIdV1) && RUN_LAUNCH_STATES.has(run.launchState) &&
      Number.isSafeInteger(run.createdAtMs) && run.createdAtMs >= 0 &&
      Number.isSafeInteger(run.updatedAtMs) && run.updatedAtMs >= run.createdAtMs &&
      (run.givenName === undefined || typeof run.givenName === "string")) &&
    value.runs.every((run, i) => i === 0 || run.operationId > value.runs[i - 1].operationId) &&
    (value.nextCursor === null || (value.runs.length === 64 && value.nextCursor === value.runs.at(-1).operationId));
}

/** What a Run's Agent is called: the name somebody gave it, or its handle. */
const calledNow = (entry) => entry.givenName ?? entry.name;

/** Whether `word` is a Run's handle or the name of its Agent. */
const goesBy = (entry, word) => [entry.name, calledNow(entry)].some((name) => agentNameKey(name) === agentNameKey(word));

/** One bounded page of the backend's durable Run records. A selector narrows
 * it to Runs whose Agent goes by it (goesBy), or whose Agent ID or operation
 * ID equals it. A backend from before names selected refuses plain words. */
export async function listRunRecords({ backend, requestBackend, selector, cursor }) {
  let response;
  try {
    response = await requestRunPage({ backend, requestBackend, selector, cursor });
  } catch (error) {
    if (!selector || isDureDomainIdV1(selector) || error?.details?.code !== "agent_spawn_list_request_invalid") throw error;
    return { error: { code: "run_not_found", message: `No agent is named "${selector}" on ${backendPlace(backend.profile.id)}. ` +
      "That backend finds agents by handle or ID only: use one of those (dure runs list shows them)." } };
  }
  const page = response.result;
  if (!validRunPage(page) || (selector && page.runs.some((entry) =>
      ![entry.agentId, entry.operationId].includes(selector) && !goesBy(entry, selector))) ||
      (cursor && page.runs.some((entry) => entry.operationId <= cursor))) {
    return { error: { code: "runs_response_invalid" } };
  }
  return { page, backend: response.backend };
}

function requestRunPage({ backend, requestBackend, selector, cursor }) {
  return requestBackend(backend.profile, {
    requestId: randomUUID(), operation: "agent_spawn.list", requiredCapabilities: ["agent_spawn.list"],
    body: { schemaVersion: 1, ...(cursor ? { after: cursor } : {}), ...(selector ? { selector } : {}) },
  }, backend.transportOptions);
}

/** The backend runtime observation of one Agent, with the whole runtime get
 * report as `runtime`, or the error reading it. */
export async function inspectAgentRuntime({ backend, requestBackend, deadlineMs }, agentId) {
  const report = await collectAgentRuntimeCommand({ args: ["get", agentId],
    resolveBackend: async () => backend, requestBackend, ...(deadlineMs === undefined ? {} : { deadlineMs }) });
  return report.ok ? { observation: report.result, runtime: report } : { error: report.error };
}

/** inspectAgentRuntime for one selection, which reads each Agent's runtime
 * view at most once however many of its steps ask, and at most
 * MAX_INSPECTED_CANDIDATES of them at a time. A page holds at most 64 Runs. */
function runtimeReader(scope) {
  const reads = new Map();
  const waiting = [];
  let active = 0;
  const read = async (agentId) => {
    if (active < MAX_INSPECTED_CANDIDATES) active += 1;
    else await new Promise((resolve) => waiting.push(resolve));
    try {
      return await inspectAgentRuntime(scope, agentId);
    } finally {
      const next = waiting.shift();
      if (next) next();
      else active -= 1;
    }
  };
  return (agentId) => {
    if (!reads.has(agentId)) reads.set(agentId, read(agentId));
    return reads.get(agentId);
  };
}

/** The project an Agent is in now: the one its runtime view names, which
 * follows a move, or else the one its Run launched in. */
function agentProjectId(run, observation) {
  return observation?.projectionContext?.project?.projectId ?? run.projectId;
}

/** Each Run that shares a name, with its Agent's runtime `observation` and
 * `state`, and the project it is in now (agentProjectId), as the selection's
 * `inspect` (runtimeReader) reads them. A Run has no `observation` or
 * `projectId` where its runtime view cannot be read. */
async function placeRuns(runs, inspect) {
  return Promise.all(runs.map(async (entry) => {
    const { observation } = await inspect(entry.agentId);
    return { entry, observation, state: runtimeStateLabel(observation),
      ...(observation ? { projectId: agentProjectId(entry, observation) } : {}) };
  }));
}

/** Runtime states of an Agent that exists now; a closed or never-started
 * Agent is gone from the app's Agent list. */
const LIVE_STATES = new Set(["stable", "transitioning"]);

const existsNow = ({ observation }) => LIVE_STATES.has(observation?.state);

/** Whether a placed Agent may run now: it exists, no change of its runtime was
 * left undone, and its Session isn't `silent` (withSessions). */
const runsNow = (run) => existsNow(run) && !run.silent && !agentRuntimeRepairTarget(run.observation);

/** What a Session's row says of a program that isn't shown running: it exited,
 * or its Host takes no connection. Any other answer, such as none in time,
 * leaves open that it runs. */
const SILENT_HEALTH = new Map([["exited", "exited"], ["stale_transport", "unreachable"]]);

/** `placed` Agents of one backend, with `silent` and that `state` where its
 * listing doesn't show the Session of their terminal running. A runtime view
 * reads `stable` whether or not the program runs: it says which Session an
 * Agent is bound to. That doesn't prove an exit; it only lets an Agent that
 * is shown running win a name. One read lists them all, those Sessions first,
 * and a listing that can't be read changes nothing. */
async function withSessions(placed, { backend, requestBackend }) {
  const sessions = placed.map(({ session, observation }) => session ?? agentRuntimeTerminalSession(observation));
  const asked = new Map(sessions.filter(Boolean).map((session) => [sessionIdentity(session), session]));
  if (asked.size === 0) return placed;
  const listed = await collectSessionQuery({ action: "list", backend, requestBackend, prioritized: [...asked.values()] });
  if (listed.kind !== "dure.sessions.list") return placed;
  const rows = new Map(listed.sessions.map((row) => [sessionIdentity(row), row]));
  // Only a backend with this capability puts the asked Sessions first.
  const lists = listed.inventoryComplete || backend.profile.expected?.capabilities?.includes(BOUNDED_BACKEND_SESSION_CATALOG_CAPABILITY);
  return placed.map((run, index) => {
    if (!sessions[index]) return run;
    const row = rows.get(sessionIdentity(sessions[index]));
    const silent = row ? SILENT_HEALTH.get(row.liveness.health) : lists ? "unreachable" : undefined;
    return silent ? { ...run, silent: true, state: silent } : run;
  });
}

/** The `placed` Agents of one backend that a name can mean for a command that
 * needs a running one: those that run now, or, when none does, those that
 * exist, or else all. All of them, too, while one can't be read, since it may
 * be the one meant. */
async function runningAgents(placed, scope) {
  if (placed.some(({ observation }) => !observation)) return placed;
  const told = placed.filter(existsNow).length > 1 ? await withSessions(placed, scope) : placed;
  return [runsNow, existsNow].map((test) => told.filter(test)).find((agents) => agents.length > 0) ?? told;
}

/** Placed Runs (placeRuns) whose Agent runs now first, so that a list of
 * candidates shows it apart from the earlier Runs of its name. */
const liveFirst = (placed) => [...placed.filter(runsNow), ...placed.filter((run) => !runsNow(run))];

/** The names the backend's project records give its projects, by project
 * ID, as `{ names }`, or `{ error }` when it cannot list them. */
async function backendProjectNames(scope) {
  const { projects, error } = await listProjects(scope);
  return projects ? { names: new Map(projects.map((project) => [project.id, project.displayName])) } : { error };
}

/** The name the backend's project records give the project the Agent of a
 * Run (or of a resolved Agent, which carries its `projectId`) is in now, or
 * undefined when they give none. */
export async function agentProjectName(scope, run, observation) {
  return (await backendProjectNames(scope)).names?.get(agentProjectId(run, observation));
}

/** `project/name` as the backend's records resolve it: what an Agent goes by
 * after the last slash, and its project's name before it. Null for any other
 * selector. */
function projectQualifiedName(selector) {
  const at = typeof selector === "string" ? selector.lastIndexOf("/") : -1;
  const name = selector?.slice(at + 1);
  return at > 0 && name.trim() ? { project: selector.slice(0, at), name } : null;
}

/** Launches that stopped and do not continue on their own. Some stopped
 * after their Agent got a runtime, so only the runtime projection can tell. */
const STOPPED_LAUNCH_STATES = new Set(["retry_required", "failed"]);

/** A same-named launch that stopped before the backend gave its Agent any
 * runtime cannot be what the name selects, so it does not shadow a Run that
 * launched. A runtime that cannot be read keeps its Run a candidate, and the
 * stopped Runs stay candidates when no same-named Run launched. */
async function launchedRunMatches(matches, inspect) {
  const stopped = matches.filter((entry) => STOPPED_LAUNCH_STATES.has(entry.launchState));
  if (stopped.length === 0) return matches;
  const observed = await Promise.all(stopped.map((entry) => inspect(entry.agentId)));
  const unlaunched = new Set(stopped.filter((_entry, i) => observed[i].observation?.state === "unmanaged")
    .map((entry) => entry.agentId));
  const launched = matches.filter((entry) => !unlaunched.has(entry.agentId));
  return launched.length ? launched : matches;
}

/** Exact IDs win over name collisions. `live`, when given,
 * picks among the Runs a name selects on a complete page the Agent that runs
 * now (liveMatches), for a command that needs a running one. `inspect` reads an Agent's runtime view for the
 * whole selection (runtimeReader) and may be shared
 * with the caller's own reads. A partial page cannot establish uniqueness, so
 * each candidate carries its exact `retry(agentId)` command. When a page has
 * no Run of that name or ID, a caller that asked the app's Agent list first
 * may pass `listAfter(cursor)`, which reads the records from a cursor, to
 * select by the beginning of an Agent or operation ID (selectRunByBeginning),
 * in `workspaceId` when given. A `name` that is the handle of one Agent and the
 * name of another selects neither (clashRefusal). Returns `{ run: undefined }`
 * when no Run record matches. */
export async function selectRunRecord({ page, selector, name = selector, retry, backend, requestBackend, live, workspaceId,
  listAfter, listed, inspect = runtimeReader({ backend, requestBackend }) }) {
  const beginning = listAfter && page.runs.length === 0 ? idBeginning(selector) : null;
  // A whole random part fits no other ID than the ones the page has.
  if (beginning && beginning.part.length < RUN_RANDOM_PART) {
    return selectRunByBeginning({ selector, beginning, retry, backend, workspaceId, listAfter, listed });
  }
  const exact = page.runs.filter((entry) => entry.agentId === selector || entry.operationId === selector);
  if (!exact.length && severalMeanings(page.runs, name, calledNow)) {
    const present = (await placeRuns(page.runs, inspect)).filter((run) => !isGone(run));
    const here = live ? await runningAgents(present, { backend, requestBackend }) : present;
    const clash = clashRefusal({ selector, name, placed: here, backend, retry });
    if (clash) return { error: clash };
    // The handle of an Agent that is gone doesn't stand in the way of a name.
    if (here.length) page = { ...page, runs: here.map(({ entry }) => entry) };
  }
  let matches = exact.length ? exact : page.runs.length > 1 && page.nextCursor === null
    ? await launchedRunMatches(page.runs, inspect) : page.runs;
  if (!exact.length && matches.length > 1 && page.nextCursor === null && live) {
    matches = await liveMatches(matches, inspect, { backend, requestBackend, ...live });
  }
  if (matches.length > 1 || (matches.length === 1 && page.nextCursor !== null)) {
    return { error: { code: "run_selector_ambiguous",
      message: `${runCount(matches, page)} Runs match ${selector}. Retry with one of them:`,
      candidates: matches.map((entry) => runCandidate(entry, retry)) } };
  }
  return { run: matches[0] };
}

/** An Agent that is gone keeps its Run record, and its handle in it. A stopped
 * one is still here, and one whose runtime can't be read may be. */
const isGone = ({ entry, observation }) => (observation?.state === "closed" && observation.closedBy === "agent_removal") ||
  (observation?.state === "unmanaged" && STOPPED_LAUNCH_STATES.has(entry.launchState));

/** The refusal of a `name` that is the handle of one of the `placed` Runs'
 * Agents and the name of another, or null when it is not: nothing says which
 * was meant, not even which of them runs. Each is retried by its ID, since the
 * word selects both. */
function clashRefusal({ selector, name, placed, backend, retry }) {
  if (!severalMeanings(placed.map(({ entry }) => entry), name, calledNow)) return null;
  return severalAgents({ selector, placed, backend, retry, why: `: ${name} is the handle of one and the name of another` });
}

/** The refusal of a selector that means several `placed` Agents of one
 * backend, each retried by its ID. */
function severalAgents({ selector, placed, backend, retry, why = "" }) {
  return { code: "run_selector_ambiguous",
    candidates: liveFirst(placed).map(({ entry, state }) => runCandidate({ ...entry, state }, retry)),
    message: `${placed.length} Agents on ${backendPlace(backend.profile.id)} match "${selector}"${why}. Retry with one of them:` };
}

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
async function liveCandidates(agents, word, scope, alone) {
  let runs = [];
  let unread = false;
  if (word && isDureDomainIdV1(word)) {
    const records = await listRunRecords({ ...scope, selector: word }).catch((error) => ({ error }));
    unread = Boolean(records.error);
    runs = records.page?.runs ?? [];
  }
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
 * counts as one that does; an unlisted one stands against no listed one, or
 * with `strict`, for what can't be taken back, nothing is chosen. When none
 * runs, the list decides, as it always does with `listedOnly`, for a command
 * that takes no other Agent. */
export async function chooseLiveAgent({ selector, registry, callerSessionId, retry, strict = false, listedOnly = false,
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
    ({ backend, ...await liveCandidates(here, word, { backend, requestBackend }, alone) })));
  unread ||= pools.some((pool) => pool.unread);
  if (strict && unread && alone) return { error: uncheckedName(agents[0], word, retry) };
  const placed = [...pools.flatMap(({ backend, placed: runs }) => runs.map((run) => ({ ...run, backend }))), ...unplaced];
  if (placed.some(({ entry }) => !entry.listed && [entry.agentId, entry.operationId].includes(selector))) return {};
  const mayRun = placed.filter((run) => !run.observation || (run.own ? !run.silent : runsNow(run)));
  const listed = mayRun.filter(({ entry }) => entry.listed);
  const others = mayRun.filter(({ entry }) => !entry.listed);
  const chosen = listed.length ? listed : placed.filter(({ entry }) => entry.listed);
  const sameProject = (run) => chosen.some(({ projectId }) => projectId && projectId === run.projectId);
  if (listed.length === 0 && others.some((run) => run.observation && reaches(run.backend) &&
    (word === selector || sameProject(run)))) return {};
  const elsewhere = (run) => run.projectId && chosen.every(({ projectId }) => projectId && projectId !== run.projectId);
  const clashes = (run) => severalMeanings([...chosen, run].map(({ entry }) => entry), word ?? "", calledNow);
  const beside = (run) => (run.observation ? sameProject(run) : strict);
  const rivals = listed.length === 0 ? [] : others.filter((run) =>
    (clashes(run) ? !(word !== selector && elsewhere(run)) : beside(run)));
  if (rivals.length > 0) {
    const all = [...chosen, ...rivals];
    const clash = severalMeanings(all.map(({ entry }) => entry), word, calledNow);
    return { error: severalAgents({ selector, placed: all, backend: rivals[0].backend, retry,
      why: clash ? `: ${word} is the handle of one and the name of another` : "" }) };
  }
  const left = listed.length ? agents.filter((agent) => listed.some(({ entry }) => entry.listed === agent)) : agents;
  if (left.length === 1) return { agent: left[0] };
  return { error: await listedAgentsAmbiguity({ selector, registry, agents: left, retry, backendOf, requestBackend }) };
}

/** The refusal to act on `agent` by `name` where nothing says whether its
 * backend has another Agent of that name. */
function uncheckedName(agent, name, retry, backend) {
  return { code: "agent_list_incomplete",
    message: `Couldn't check ${backendPlace(backend?.profile?.id ?? agentNamedBackend(agent) ?? "its backend")} for another Agent ` +
      `named "${name}". To be sure, use its ID: ${dureCommandLine(retry(agent.id))}` };
}

/** The Agent a `selector` chose in the app's list (`agent`), checked against
 * the records of its backend, which can have Agents the list does not:
 * `{ agent }`; `{}` when the selector is another Agent's exact ID there; or
 * `{ error }` when another Agent goes by the word the other way (clashRefusal),
 * for project/name one in the same project. Only a word that can be a handle
 * is checked. Where the records can't be read the list decides, or with
 * `strict`, for what can't be taken back, nothing is chosen. */
export async function checkedChoice({ selector, agent, retry, resolveBackend, strict = false,
  requestBackend = performBackendProfileRequest }) {
  if ([agent.id, agent.sessionId].includes(selector)) return { agent };
  const listed = { ...agent, agentId: agent.id, givenName: agentDisplayName(agent) };
  const byProject = !goesBy(listed, selector) && selector.startsWith(`${agent.project}/`);
  const name = byProject ? selector.slice(agent.project.length + 1) : selector;
  if (!goesBy(listed, name) || !isDureDomainIdV1(name)) return { agent };
  let backend;
  try {
    backend = await resolveBackend(agent);
    if (!backend?.profile || backend.error) throw backend?.error ?? new Error("No backend is available.");
    if (!agentMayRunOn(agent, backend)) return { agent };
    const scope = { backend, requestBackend };
    const { page, error } = await listRunRecords({ ...scope, selector: name });
    if (error) throw error;
    if (page.runs.some((entry) => entry.agentId !== agent.id && [entry.agentId, entry.operationId].includes(selector))) return {};
    const own = page.runs.find((entry) => entry.agentId === agent.id);
    const runs = [{ ...own, ...listed }, ...page.runs.filter((entry) => entry !== own)];
    if (!severalMeanings(runs, name, calledNow)) return { agent };
    const [chosen, ...others] = await placeRuns(runs, runtimeReader(scope));
    const elsewhere = ({ projectId }) => byProject && projectId && chosen.projectId && projectId !== chosen.projectId;
    const clash = clashRefusal({ selector, name, backend, retry,
      placed: [chosen, ...others.filter((run) => !isGone(run) && !elsewhere(run))] });
    return clash ? { error: clash } : { agent };
  } catch {
    if (!strict) return { agent };
    return { error: uncheckedName(agent, name, retry, backend) };
  }
}

/** How many Runs a page holds, or that it holds only some of them. */
const runCount = (runs, page) => (page.nextCursor === null ? `${runs.length}` : `More than ${runs.length}`);

/** A Run as a candidate of a selector that names several, with the exact
 * `retry(agentId)` command that selects only it. */
function runCandidate(entry, retry) {
  return { agentId: entry.agentId, name: entry.name, ...(entry.givenName ? { givenName: entry.givenName } : {}),
    projectId: entry.projectId, providerId: entry.providerId,
    operationId: entry.operationId, launchState: entry.launchState, ...(entry.state ? { state: entry.state } : {}),
    retry: retry(entry.agentId) };
}

/** The Runs among `runs`, which share a name, whose Agent a command that
 * needs a running one can mean (runningAgents), each labelled with its state.
 * Of several that run, the one in the caller's own project is meant when
 * exactly one is there. Projects come from each Agent's runtime view, which
 * follows a move; a Run record keeps the project it launched in. While none
 * exists now, or one can't be read, every Run stays, those that run first. */
async function liveMatches(runs, inspect, { environment, ...scope }) {
  const agents = await runningAgents(await placeRuns(runs, inspect), scope);
  const labelled = ({ entry, state }) => ({ ...entry, state });
  if (agents.length < 2 || !agents.every(existsNow)) return liveFirst(agents).map(labelled);
  const projectId = await callerProjectId({ ...scope, environment, inspect });
  const own = agents.filter((run) => projectId && run.projectId === projectId);
  return (own.length === 1 ? own : agents).map(labelled);
}

/** A runtime label for choosing between candidates, not proof of liveness.
 * A runtime that hibernated reads `dormant`, as dure runtime get says. */
export function runtimeStateLabel(observation) {
  if (!observation?.state) return "unavailable";
  if (agentRuntimeWakeTarget(observation)) return "dormant";
  return ["closed", "transitioning"].includes(observation.state) && typeof observation.stage === "string"
    ? `${observation.state}:${observation.stage}` : observation.state;
}

/** The Agent or Run with the name that selects it in the app's Agent list,
 * as `selector`. One the list does not hold is returned unchanged. */
export function withSelector(registry, entry) {
  const listed = registry?.state === "available"
    ? registry.agents.find((agent) => agent.id === entry.agentId) : undefined;
  const selector = listed && agentSelector(registry, listed);
  return selector ? { ...entry, selector } : entry;
}

/** An Agent of the app's Agent list as a candidate of a selector, with the
 * name that selects only it as `selector` (agentSelector), when one does. */
function listedCandidate(registry, agent) {
  const selector = agentSelector(registry, agent);
  return { agentId: agent.id, name: agentDisplayName(agent) ?? null,
    project: typeof agent.project === "string" ? agent.project : null,
    providerId: typeof agent.provider === "string" ? agent.provider : null, ...candidateDetails(agent),
    ...(selector ? { selector } : {}) };
}

/** The app's Agent list maps a name, project/name, Session or pane to an
 * Agent ID; it never proves that the selected backend owns a runtime for that
 * Agent. An Agent the list places on another backend is not a candidate,
 * unless `backend` is null, for the app, which acts on its Agents anywhere. */
function clientAgentCandidates(registry, selector, backend, options) {
  if (registry?.state !== "available") return [];
  return listedCandidates(registry, matchingAgents(registry, selector, options), backend);
}

/** `agents` of the app's list as candidates (clientAgentCandidates). */
function listedCandidates(registry, agents, backend) {
  const seen = new Set();
  return agents
    .filter((agent) => (backend === null || agentMayRunOn(agent, backend)) && isDureDomainIdV1(agent.id) &&
      !seen.has(agent.id) && seen.add(agent.id))
    .map((agent) => listedCandidate(registry, agent));
}

/** Candidates of a word that is one's handle and another's name are each
 * retried by ID: project/name would hold the word that means both. */
function byIdInClash(candidates, word) {
  const called = candidates.map(({ name, handle, givenName = name }) => ({ name: handle ?? name, givenName }));
  return severalMeanings(called, word, calledNow) ? candidates.map((candidate) => ({ ...candidate, selector: undefined })) : candidates;
}

/** The refusal of a selector that names several Agents: it selects none of
 * the `candidates`, and lists each with its runtime state, as `inspect` reads
 * the first MAX_INSPECTED_CANDIDATES of them, and the exact `retry(agentId)`
 * command that selects only it (formatRunCandidates). */
async function ambiguousSelection({ selector, candidates, inspect, retry, bySession = false }) {
  const inspected = await Promise.all(candidates.map(async (candidate, index) => ({
    ...candidate,
    state: index < MAX_INSPECTED_CANDIDATES
      ? runtimeStateLabel((await inspect(candidate.agentId)).observation) : "not_inspected",
    retry: retry(candidate.agentId),
  })));
  return { code: "run_selector_ambiguous", candidates: byIdInClash(inspected, selector),
    message: `${candidates.length} Agents ${bySession ? "are bound to Session" : "match"} ${selector}. ` +
      "Retry with one of them:" };
}

/** The refusal of a selector that several Agents of the app's Agent list
 * share (`agents`, as matchingAgents selects them), as resolveRunAgent
 * refuses one: each with its runtime state on the backend the list places it
 * on (`backendOf`), since the list itself never says whether an Agent still
 * runs, and named by what selects only it. */
export function listedAgentsAmbiguity({ selector, registry, agents, retry,
  backendOf = listedAgentBackend, requestBackend = performBackendProfileRequest }) {
  const listed = new Map(agents.map((agent) => [agent.id, agent]));
  const inspect = async (agentId) =>
    inspectAgentRuntime({ backend: await backendOf(listed.get(agentId)), requestBackend }, agentId);
  return ambiguousSelection({ selector, candidates: agents.map((agent) => listedCandidate(registry, agent)),
    inspect, retry });
}

/** A selector's ambiguity refusal as text, last `closing`, which says that
 * nothing was selected, so that the last line never reads as a candidate. */
export function ambiguousSelectionText({ message, candidates }, closing = "No Agent was selected.") {
  return [message, ...formatRunCandidates(candidates), closing].join("\n");
}

/** The Run records in the workspace `workspaceId` selects, typed whole or as
 * a beginning (#2924); all of them without one. */
const inWorkspace = (runs, workspaceId) =>
  runs.filter((entry) => workspaceId === undefined || idFits(entry.workspaceId, workspaceId));

/** Whether a typed `workspaceId`, a beginning, selected `runs` in more than
 * one workspace. */
const severalWorkspaces = (runs, workspaceId) =>
  workspaceId !== undefined && new Set(runs.map((entry) => entry.workspaceId)).size > 1;

/** The refusal of a workspace beginning that fits the workspaces of several
 * Runs: it picks none, and each Run is retried by its own ID. */
function workspacesRefusal({ runs, page, selector, workspaceId, retry }) {
  return { error: { code: "run_selector_ambiguous", candidates: runs.map((entry) => runCandidate(entry, retry)),
    message: `${runCount(runs, page)} Runs match ${selector} in workspaces that begin with ${workspaceId}. ` +
      "Retry with one of them:" } };
}

function outsideWorkspace(selector, backend, workspaceId) {
  return { error: { code: "run_not_found",
    message: `No Agent ${selector} on backend ${backend.profile.id} is in workspace ${workspaceId}.` } };
}

/** The Runs among `runs`, which share a name, whose Agent is in a project
 * named `qualified.project` now (placeRuns), with the backend's project
 * `names`; or why `selector` selects none. Where it cannot tell whether a Run
 * is in that project, it selects none and lists each Run that may be. */
async function inNamedProject({ runs, page, qualified, selector, retry, backend, requestBackend, inspect }) {
  const backendId = backend.profile.id;
  const { names, error } = await backendProjectNames({ backend, requestBackend });
  if (error) {
    return { error: { code: error.code, message: `Could not read the project names on backend ${backendId} ` +
      `(${error.remoteCode ?? error.code}) to find ${selector}. Select the Agent by its Run name or Agent ID.` } };
  }
  const projectIds = new Set([...names].filter(([, name]) => name === qualified.project).map(([id]) => id));
  if (projectIds.size === 0) {
    return { error: { code: "run_not_found", message: `No project on backend ${backendId} is named ` +
      `${qualified.project}. List them with ${dureCommandLine(["projects", "list", "--backend", backendId])}.` } };
  }
  // A partial page leaves Runs with the name unread, wherever they are.
  const partial = page.nextCursor !== null;
  const placed = (partial ? runs.map((entry) => ({ entry })) : await placeRuns(runs, inspect))
    .filter(({ projectId }) => projectId === undefined || projectIds.has(projectId));
  if (placed.some(({ projectId }) => projectId === undefined)) {
    const unplaced = partial
      ? `${runCount(runs, page)} Runs are named ${qualified.name}, too many to read which are in project ` +
        `${qualified.project} now.`
      : `Where some Runs named ${qualified.name} are now cannot be read, so ${selector} may select any of these.`;
    return { error: { code: "run_selector_ambiguous", message: `${unplaced} Retry with one of them:`,
      candidates: liveFirst(placed).map(({ entry, state }) => runCandidate({ ...entry, state }, retry)) } };
  }
  const inProject = placed.map(({ entry }) => entry);
  if (inProject.length === 0) {
    return { error: { code: "run_not_found",
      message: `No Agent named ${qualified.name} is in project ${qualified.project} on backend ${backendId}.` } };
  }
  return { runs: inProject, names };
}

/** The candidates `name` selected, named as the app's Agent list names
 * Agents when the backend names its projects: `project`, the name of the
 * project each one's Agent is in now, and `selector`, the project/name that
 * selects only that one. Projects come from the reads that resolve
 * project/name (placeRuns of every Run with the name), and a selector is
 * offered only when each of those Runs was placed, so it selects its
 * candidate. */
async function withProjectNames({ candidates, namesakes, name, names, backend, requestBackend, inspect }) {
  const known = names ?? (await backendProjectNames({ backend, requestBackend })).names;
  if (!known) return candidates;
  const placed = await placeRuns(namesakes, inspect);
  const projects = new Map(placed.map(({ entry, projectId }) => [entry.agentId, known.get(projectId)]));
  const selectable = placed.every(({ projectId }) => projectId !== undefined);
  const projectOf = (candidate) => projects.get(candidate.agentId);
  const unique = (project) => selectable && candidates.filter((other) => projectOf(other) === project).length === 1;
  return candidates.map((candidate) => {
    const project = projectOf(candidate);
    return project === undefined ? candidate
      : { ...candidate, project, ...(unique(project) ? { selector: `${project}/${name}` } : {}) };
  });
}

/** The Run whose Agent or operation ID starts with `beginning` (idBeginning)
 * in the backend's records, `{ listed }` for the one Agent of the app's list
 * among `listed` it fits instead, or `{ run: undefined }` when none does. A
 * Run's operation and Agent IDs share their random part (`spawn-<part>`,
 * `agent-<part>`), and the backend lists Runs in operation ID order, so every
 * Run that fits follows `spawn-<beginning>` on one page. A beginning that fits
 * several Agents of both, or a page that may not hold them all, selects none
 * of them. */
async function selectRunByBeginning({ selector, beginning, retry, backend, workspaceId, listAfter, listed = [] }) {
  const read = await listAfter(`spawn-${beginning.part}`);
  if (read.error) return read;
  const { page } = read;
  const fitting = page.runs.filter((entry) =>
    beginsWith(entry.agentId, beginning) || beginsWith(entry.operationId, beginning));
  const runs = inWorkspace(fitting, workspaceId);
  const others = listed.filter((candidate) => !fitting.some((entry) => entry.agentId === candidate.agentId));
  if (runs.length + others.length === 0 && fitting.length > 0) return outsideWorkspace(selector, backend, workspaceId);
  const complete = page.nextCursor === null || fitting.length < page.runs.length;
  if (severalWorkspaces(runs, workspaceId)) {
    return workspacesRefusal({ runs, page: { nextCursor: complete ? null : page.nextCursor }, selector, workspaceId, retry });
  }
  if (runs.length + others.length > 1 || (runs.length === 1 && !complete)) {
    const count = runCount([...runs, ...others], { nextCursor: complete ? null : page.nextCursor });
    return { error: { code: "run_selector_ambiguous",
      message: `${count} ${others.length ? "Agents" : "Runs"} match ${selector}. Retry with one of them:`,
      candidates: [...runs.map((entry) => runCandidate(entry, retry)),
        ...others.map((candidate) => ({ ...candidate, retry: retry(candidate.agentId) }))] } };
  }
  return others.length ? { listed: others[0] } : { run: runs[0] };
}

/** The Run a Run name, Agent ID, operation ID, `qualified` project/name or
 * the beginning of an Agent or operation ID selects in the backend's records
 * (selectRunRecord), with `{ run: undefined }` when none does. A project/name
 * the records do not resolve is not found, since it names nothing else. */
async function selectRecordedRun({ selector, qualified, retry, backend, requestBackend, workspaceId, live,
  listedAgents }) {
  const scope = { backend, requestBackend };
  const name = qualified?.name ?? selector;
  const listed = await listRunRecords({ ...scope, selector: name });
  if (listed.error) return listed;
  const named = qualified ? listed.page.runs.filter((entry) => goesBy(entry, name)) : listed.page.runs;
  const runs = inWorkspace(named, workspaceId);
  if (runs.length === 0 && named.length > 0) return outsideWorkspace(selector, backend, workspaceId);
  if (severalWorkspaces(runs, workspaceId)) return workspacesRefusal({ runs, page: listed.page, selector, workspaceId, retry });
  const namesakes = runs.filter((entry) => goesBy(entry, name));
  const inspect = runtimeReader(scope);
  const placed = qualified
    ? await inNamedProject({ runs: namesakes, page: listed.page, qualified, selector, retry, ...scope, inspect })
    : { runs };
  if (placed.error) return placed;
  const selection = await selectRunRecord({ page: { ...listed.page, runs: placed.runs }, selector, name, retry, ...scope,
    live, inspect, workspaceId, listed: listedAgents, listAfter: (cursor) => listRunRecords({ ...scope, cursor }) });
  if (selection.error?.candidates && namesakes.length && listed.page.nextCursor === null) {
    const candidates = await withProjectNames({ candidates: selection.error.candidates, namesakes, name,
      names: placed.names, ...scope, inspect });
    return { error: { ...selection.error, candidates: byIdInClash(candidates, name) } };
  }
  return qualified && selection.run ? { run: { ...selection.run, selector } } : selection;
}

/** The whole Agent ID an ID beginning selects among the app's list, on any
 * backend, and the Run records of `backend` (selectRunByBeginning), for the
 * app, whose own lookups take names and whole IDs: `{ agentId }`, `{ error }`
 * when it fits several, `{ fitsNone: true }` when it fits none, or `{}` for a
 * selector that is no beginning, that a whole ID or a name alone selects, or
 * that the records could not be read for (`unread`, the reason), which the
 * caller then reports as it would without a beginning. A name
 * that is also the beginning of another Agent's ID selects several: the
 * removal it is for is permanent, and text shows Agents by beginnings. */
export async function wholeAgentId({ selector, retry, registry, backend, requestBackend }) {
  if (!shortForm(selector)) return {};
  const listedNamesakes = matchingAgents(registry, selector, { beginnings: false });
  const whole = ({ id, sessionId }) => id === selector || sessionId === selector;
  if (listedNamesakes.some(whole) || !backend?.profile || backend.error) return {};
  const scope = { backend, requestBackend };
  const named = await listRunRecords({ ...scope, selector });
  if (named.error) return { unread: named.error };
  if (named.page.runs.some((entry) => entry.agentId === selector || entry.operationId === selector)) return {};
  const listed = registry?.state === "available"
    ? listedCandidates(registry, agentsByBeginning(registry, selector), null) : [];
  const selection = await selectRunRecord({ page: { ...named.page, runs: [] }, selector, retry, ...scope, listed,
    listAfter: (cursor) => listRunRecords({ ...scope, cursor }) });
  if (selection.error && !selection.error.candidates) return { unread: selection.error };
  const namesakes = uniqueAgents([...listedNamesakes.map((agent) => listedCandidate(registry, agent)),
    ...named.page.runs.map((entry) => runCandidate(entry, retry))]);
  if (namesakes.length === 0) {
    const agentId = selection.run?.agentId ?? selection.listed?.agentId;
    return selection.error ? selection : agentId ? { agentId } : { fitsNone: true };
  }
  const fitting = selection.error?.candidates ?? [selection.run && runCandidate(selection.run, retry), selection.listed]
    .filter(Boolean);
  const others = fitting.filter((candidate) => !namesakes.some(({ agentId }) => agentId === candidate.agentId));
  if (others.length === 0) return {};
  // Each is retried by its ID, since the name is the word that selects several.
  const candidates = [...namesakes, ...others].map((candidate) =>
    ({ ...candidate, selector: undefined, retry: retry(candidate.agentId) }));
  return { error: { code: "run_selector_ambiguous", candidates, message: `${candidates.length} Agents match ` +
    `${selector}: by name and by the beginning of an ID. Retry with one of them:` } };
}

/** The candidates in order, each Agent once. */
function uniqueAgents(candidates) {
  return candidates.filter((candidate, index) =>
    candidates.findIndex(({ agentId }) => agentId === candidate.agentId) === index);
}

/** The Agent a selector names on this backend: `{ run }` when it has a Run
 * record, or `{ agent, observation }` when it has none. An Agent in the app's
 * list comes before the Runs that used its name earlier, because every
 * project reuses the same names. `retry(agentId)` is the command, as
 * arguments, that repeats the caller's request for one exact candidate. With
 * `workspaceId`, only an Agent in that workspace is selected. `live` picks
 * the Agent that runs now among those that share a name (selectRunRecord). The beginning of an ID
 * (short-id.mjs) selects as the list's or else the records' Agent IDs fit it.
 * An Agent without a Run record comes with the runtime get report its
 * selection read, as `runtime`; the refusal of the one such Agent it
 * selected, because the backend manages no runtime for it, carries that
 * candidate as `unmanaged`, for runtimeToActOn. */
export async function resolveRunAgent({ selector, retry, registry, backend, requestBackend, workspaceId, live, strict }) {
  let projected = clientAgentCandidates(registry, selector, backend, { beginnings: false });
  if (projected.length === 1) {
    const choice = await checkedChoice({ selector, agent: registry.agents.find(({ id }) => id === projected[0].agentId),
      retry, requestBackend, resolveBackend: async () => backend, strict });
    if (choice.error) return { error: choice.error };
    if (!choice.agent) projected = [];
  }
  // A listed Agent has its ID.
  const recordSelector = projected.length === 1 ? projected[0].agentId : selector;
  const qualified = projected.length ? null : projectQualifiedName(selector);
  if (projected.length < 2) {
    // Where neither the list nor the records have that name or ID, a
    // beginning selects among the Agents of both that it fits.
    const listedAgents = projected.length ? [] : clientAgentCandidates(registry, selector, backend);
    const select = (qualified) => selectRecordedRun({ selector: recordSelector, qualified, retry, backend, requestBackend,
      workspaceId, live, listedAgents });
    let selection = await select(qualified);
    // A name in plain words can hold a slash that sets no project apart.
    if (qualified && selection.error?.code === "run_not_found") {
      const whole = await select(null);
      if (whole.run || whole.error?.candidates) selection = whole;
    }
    if (selection.error) return { error: selection.error };
    if (selection.run) return { run: withSelector(registry, selection.run) };
    if (selection.listed) projected = [selection.listed];
  }
  const resolved = await resolveAgentWithoutRun({ selector, retry, registry, projected, backend, requestBackend });
  return workspaceId === undefined || resolved.error || idFits(resolved.agent.workspaceId, workspaceId)
    ? resolved : outsideWorkspace(selector, backend, workspaceId);
}

export const NATIVE_SESSION_RESOLVE_CAPABILITY = "agent_runtime.native_session.resolve.v1";
const MAX_SESSION_OWNERS = 8;

function validSessionResolution(value, sessionId) {
  return value?.schemaVersion === 1 && value.sessionId === sessionId && typeof value.complete === "boolean" &&
    Array.isArray(value.agents) && value.agents.length <= MAX_SESSION_OWNERS &&
    value.agents.every((owner) => isDureDomainIdV1(owner?.agentId) && isDureDomainIdV1(owner.workspaceId) &&
      Number.isSafeInteger(owner.bindingGeneration) && owner.bindingGeneration > 0);
}

/** The IDs of the Agents whose backend binding names this native Session, or
 * null when the backend cannot say. This needs no app Agent list, so it still
 * resolves a live Session after the app lost its state. It maps identity only;
 * the caller re-reads each Agent's runtime. */
export async function sessionAgentIds({ sessionId, workspaceId, backend, requestBackend }) {
  if (!backend.profile.expected?.capabilities?.includes(NATIVE_SESSION_RESOLVE_CAPABILITY)) return null;
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: NATIVE_SESSION_RESOLVE_CAPABILITY,
      requiredCapabilities: [NATIVE_SESSION_RESOLVE_CAPABILITY],
      body: { schemaVersion: 1, sessionId, ...(workspaceId ? { workspaceId } : {}) },
    }, backend.transportOptions);
  } catch (error) {
    // A backend started before this read keeps resolving Agent IDs only.
    if (error?.code === "backend_transport_capability_missing") return null;
    throw error;
  }
  if (!validSessionResolution(response.result, sessionId)) {
    throw Object.assign(new Error("The backend returned an invalid Session lookup."), { code: "runs_response_invalid" });
  }
  return response.result.agents.filter((owner) => !workspaceId || owner.workspaceId === workspaceId).map((owner) => owner.agentId);
}

/** Whether this process runs inside the source a runtime observation names:
 * in its Terminal Session, or as a Chat Agent's tool shell. That source cannot
 * become idle while this process waits for it. */
export async function callerIsSource(observation, { environment, backend, requestBackend }) {
  const claim = callerClaim(environment);
  if (claim?.agentId) return claim.agentId === (observation?.receipt?.agentId ?? observation?.agentId);
  // A pending switch names the Agent but carries no session receipt.
  if (claim?.session && observation?.state === "transitioning") {
    const owners = await sessionAgentIds({ ...claim.session, backend, requestBackend });
    return owners?.includes(observation.agentId) ?? false;
  }
  const session = claim?.session && agentRuntimeTerminalSession(observation);
  return Boolean(session && session.sessionId === claim.session.sessionId &&
    session.workspaceId === claim.session.workspaceId);
}

/** The Agent this process runs for (callerClaim): the one a Chat agent's
 * tool shell names, or the one Agent the backend binds to the Session it runs
 * in. Null when there is none; a backend that cannot say throws. */
async function callerAgentId({ environment, backend, requestBackend }) {
  const claim = callerClaim(environment);
  if (!claim) return null;
  if (claim.agentId) return claim.agentId;
  const owners = await sessionAgentIds({ sessionId: claim.session.sessionId, backend, requestBackend }) ?? [];
  return owners.length === 1 ? owners[0] : null;
}

/** The project the Agent this process runs for is in now, read through the
 * selection's `inspect`, or null when there is none or the backend cannot say. */
async function callerProjectId(scope) {
  try {
    const agentId = await callerAgentId(scope);
    if (!agentId) return null;
    const { observation } = await scope.inspect(agentId);
    const projectId = observation?.projectionContext?.project?.projectId;
    return isDureDomainIdV1(projectId) ? projectId : null;
  } catch {
    return null;
  }
}

/** The Run that started the Agent this process runs for, as its backend
 * records it, or null when there is none; a backend that cannot say throws. */
export async function callerRun(scope) {
  const agentId = await callerAgentId(scope);
  if (!agentId) return null;
  const { page, error } = await listRunRecords({ ...scope, selector: agentId });
  if (error) throw Object.assign(new Error("The backend returned an invalid Run list."), { code: error.code });
  return page.runs.find((entry) => entry.agentId === agentId) ?? null;
}

async function sessionAgentCandidates({ selector, backend, requestBackend }) {
  const agentIds = await sessionAgentIds({ sessionId: selector, backend, requestBackend });
  return agentIds?.map((agentId) => ({ agentId, name: null, project: null, providerId: null })) ?? null;
}

/** Resolve an app-launched, resumed or imported Agent that has no spawn
 * receipt. The backend's runtime projection is the authority for the result. */
async function resolveAgentWithoutRun({ selector, retry, registry, projected, backend, requestBackend }) {
  const backendId = backend.profile.id;
  let candidates = projected.length ? projected
    : isDureDomainIdV1(selector) ? [{ agentId: selector, name: null, project: null, providerId: null }] : [];
  if (candidates.length === 0) {
    return { error: { code: "run_not_found", message: registry?.state === "available"
      ? `No Agent on backend ${backendId} matches ${selector}. List Agents with dure ls, or select the backend ` +
        "that runs it with --backend."
      : `The app's name projection is unavailable to resolve ${selector}. Select a Run name or an exact Agent ID.` } };
  }
  const inspect = (agentId) => inspectAgentRuntime({ backend, requestBackend }, agentId);
  let bySession = false;
  let sessionLookup = false;
  let direct;
  if (!projected.length) {
    // An exact Agent ID wins. Otherwise the selector may be a Session the app
    // no longer lists, for example after it lost its panes and Agent list.
    direct = await inspect(selector);
    if (direct.error) return { error: direct.error };
    if (direct.observation.state === "unmanaged") {
      const owners = await sessionAgentCandidates({ selector, backend, requestBackend });
      sessionLookup = owners !== null;
      if (owners?.length) {
        candidates = owners;
        bySession = true;
        direct = undefined;
      }
    }
  }
  if (candidates.length > 1) {
    return { error: await ambiguousSelection({ selector, candidates, inspect, retry, bySession }) };
  }
  const candidate = withSelector(registry, candidates[0]);
  const named = candidate.selector ?? candidate.agentId;
  const { observation, runtime, error } = direct ?? await inspect(candidate.agentId);
  if (error) return { error };
  if (observation.state === "unmanaged") {
    return { unmanaged: candidate, error: { code: "run_not_found", agentId: candidate.agentId, message: bySession
      ? `Session ${selector} is bound to Agent ${named}, which has no managed runtime on backend ` +
        `${backendId}.`
      : sessionLookup
        ? `No Run record, managed Agent ID or bound Session on backend ${backendId} matches ${selector}. ` +
          "List live Sessions with dure ls --alive, or select the backend that runs it with --backend."
        : projected.length || registry?.state === "available"
          ? `Agent ${named} has no managed runtime and no Run record on backend ${backendId}. ` +
            "Select the backend that runs it with --backend."
          : `No Run record or managed Agent ID on backend ${backendId} matches ${selector}, and the app's name ` +
            "projection is unavailable to resolve a name or Session. Select an exact Agent ID." } };
  }
  return { observation, runtime, agent: agentWithoutRun(candidate, observation) };
}

/** A selected Agent without a Run record, as its backend's runtime view
 * describes it; the candidate gives what that view does not. */
function agentWithoutRun(candidate, observation) {
  const context = observation.projectionContext;
  return {
    agentId: candidate.agentId, name: candidate.name,
    ...(candidate.selector ? { selector: candidate.selector } : {}),
    providerId: context?.agent?.providerId ?? observation.receipt?.providerId ?? candidate.providerId,
    workspaceId: context?.agent?.workspaceId ?? null, projectId: context?.project?.projectId ?? null,
  };
}

/**
 * The selection a switch or resume acts on (resolveRunAgent's answer), with
 * `runtime`, the runtime get report of its Agent, read before anything stops,
 * starts or changes: the one the selection read, if it read one, or else a new
 * read. An Agent the backend showed no managed runtime selection for is read
 * once more, since a launch or the app may have recorded one since then
 * (#2921). There is one such read at most, and it bypasses the selection's own
 * reads: when the selection's answer was the unmanaged one, it is the read
 * that answer leaves the action to make. An Agent without a Run record that
 * still has none keeps the selection's refusal; for one with a Run record,
 * `runtime` shows whether it still has none.
 */
export async function runtimeToActOn({ resolved, backend, requestBackend }) {
  const { run, agent, unmanaged } = resolved;
  if (resolved.error && !unmanaged) return resolved;
  const read = () => collectAgentRuntimeCommand({ args: ["get", (run ?? agent ?? unmanaged).agentId],
    resolveBackend: async () => backend, requestBackend });
  let runtime = resolved.runtime ?? await read();
  if (!unmanaged && runtime.ok && runtime.result.state === "unmanaged") runtime = await read();
  if (!unmanaged) return { ...resolved, runtime };
  if (!runtime.ok) return { error: runtime.error };
  return runtime.result.state === "unmanaged" ? { error: resolved.error }
    : { agent: agentWithoutRun(unmanaged, runtime.result), observation: runtime.result, runtime };
}
