import { randomUUID } from "node:crypto";
import { collectAgentRuntimeCommand } from "./agent-runtime-command.mjs";
import { agentDisplayName, agentMayRunOn, agentSelector, matchingAgents } from "./client-registry.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";

const MAX_INSPECTED_CANDIDATES = 8;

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
      Number.isSafeInteger(run.updatedAtMs) && run.updatedAtMs >= run.createdAtMs) &&
    value.runs.every((run, i) => i === 0 || run.operationId > value.runs[i - 1].operationId) &&
    (value.nextCursor === null || (value.runs.length === 64 && value.nextCursor === value.runs.at(-1).operationId));
}

/** One bounded page of the backend's durable Run records. A selector narrows
 * it to Runs whose name, Agent ID or operation ID equals the selector. */
export async function listRunRecords({ backend, requestBackend, selector, cursor }) {
  const response = await requestBackend(backend.profile, {
    requestId: randomUUID(), operation: "agent_spawn.list", requiredCapabilities: ["agent_spawn.list"],
    body: { schemaVersion: 1, ...(cursor ? { after: cursor } : {}), ...(selector ? { selector } : {}) },
  }, backend.transportOptions);
  const page = response.result;
  if (!validRunPage(page) || (selector && page.runs.some((entry) =>
      ![entry.name, entry.agentId, entry.operationId].includes(selector))) ||
      (cursor && page.runs.some((entry) => entry.operationId <= cursor))) {
    return { error: { code: "runs_response_invalid" } };
  }
  return { page, backend: response.backend };
}

/** The backend runtime observation of one Agent, or the error reading it. */
export async function inspectAgentRuntime({ backend, requestBackend, deadlineMs }, agentId) {
  const report = await collectAgentRuntimeCommand({ args: ["get", agentId],
    resolveBackend: async () => backend, requestBackend, ...(deadlineMs === undefined ? {} : { deadlineMs }) });
  return report.ok ? { observation: report.result } : { error: report.error };
}

/** Launches that stopped and do not continue on their own. Some stopped
 * after their Agent got a runtime, so only the runtime projection can tell. */
const STOPPED_LAUNCH_STATES = new Set(["retry_required", "failed"]);

/** A same-named launch that stopped before the backend gave its Agent any
 * runtime cannot be what the name selects, so it does not shadow a Run that
 * launched. A runtime that cannot be read keeps its Run a candidate, and the
 * stopped Runs stay candidates when no same-named Run launched. */
async function launchedRunMatches(matches, runtime) {
  const stopped = matches.filter((entry) => STOPPED_LAUNCH_STATES.has(entry.launchState))
    .slice(0, MAX_INSPECTED_CANDIDATES);
  if (stopped.length === 0) return matches;
  const observed = await Promise.all(stopped.map((entry) => inspectAgentRuntime(runtime, entry.agentId)));
  const unlaunched = new Set(stopped.filter((_entry, i) => observed[i].observation?.state === "unmanaged")
    .map((entry) => entry.agentId));
  const launched = matches.filter((entry) => !unlaunched.has(entry.agentId));
  return launched.length ? launched : matches;
}

/** Exact IDs win over name collisions. `narrow(runs)`, when given, picks
 * among the Runs a name selects on a complete page; it may label each with
 * its runtime `state`. A partial page cannot establish uniqueness, so each
 * candidate carries its exact `retry(agentId)` command. Returns
 * `{ run: undefined }` when no Run record matches. */
export async function selectRunRecord({ page, selector, retry, backend, requestBackend, narrow }) {
  const exact = page.runs.filter((entry) => entry.agentId === selector || entry.operationId === selector);
  let matches = exact.length ? exact : page.runs.length > 1 && page.nextCursor === null
    ? await launchedRunMatches(page.runs, { backend, requestBackend }) : page.runs;
  if (!exact.length && matches.length > 1 && page.nextCursor === null && narrow) matches = await narrow(matches);
  if (matches.length > 1 || (matches.length === 1 && page.nextCursor !== null)) {
    return { error: { code: "run_selector_ambiguous",
      message: `${page.nextCursor === null ? matches.length : "More than " + matches.length} Runs match ${selector}. Retry with one of them:`,
      candidates: matches.map((entry) => ({ agentId: entry.agentId, name: entry.name, projectId: entry.projectId,
        providerId: entry.providerId, operationId: entry.operationId, launchState: entry.launchState,
        ...(entry.state ? { state: entry.state } : {}), retry: retry(entry.agentId) })) } };
  }
  return { run: matches[0] };
}

/** Runtime states of an Agent that exists now; a closed or never-started
 * Agent is gone from the app's Agent list. */
const LIVE_STATES = new Set(["stable", "transitioning"]);

/** A `narrow` (selectRunRecord) that picks among the Runs a name shares as
 * the app's Agent list does: it holds only Agents that exist now, and a name
 * several of them share selects the one in the caller's own project when
 * exactly one there has it. Projects come from each Agent's runtime view,
 * which follows a move; a Run record keeps the project it launched in. When
 * no Agent with the name exists now, or too many share it to read, or one of
 * their runtimes cannot be read (it may be the one meant), every Run stays a
 * candidate, each labelled with its runtime state. */
export function liveAgentsInCallerProject({ backend, requestBackend, environment }) {
  const scope = { backend, requestBackend };
  return async (runs) => {
    if (runs.length > MAX_INSPECTED_CANDIDATES) return runs;
    const observed = await Promise.all(runs.map(async (entry) => {
      const { observation } = await inspectAgentRuntime(scope, entry.agentId);
      return { entry: { ...entry, state: runtimeStateLabel(observation) }, observation };
    }));
    const live = observed.filter(({ observation }) => LIVE_STATES.has(observation?.state));
    if (live.length === 0 || observed.some(({ observation }) => !observation)) return observed.map(({ entry }) => entry);
    const projectId = live.length > 1 ? await callerProjectId({ ...scope, environment }) : null;
    const own = live.filter(({ observation }) => projectId && observation.projectionContext?.project?.projectId === projectId);
    return (own.length === 1 ? own : live).map(({ entry }) => entry);
  };
}

/** A runtime label for choosing between candidates, not proof of liveness. */
export function runtimeStateLabel(observation) {
  if (!observation?.state) return "unavailable";
  return ["closed", "transitioning"].includes(observation.state) && typeof observation.stage === "string"
    ? `${observation.state}:${observation.stage}` : observation.state;
}

/** Each candidate by name, with the command that selects only it: by its
 * `selector`, or by the Agent ID its exact `retry` carries when no name can. */
export function formatRunCandidates(candidates = []) {
  return candidates.flatMap((candidate) => [
    `  ${candidate.name ?? "-"}\t${candidate.project ?? candidate.projectId ?? "-"}\t` +
      `${candidate.state ?? candidate.launchState ?? "-"}`,
    `    ${dureCommandLine(candidate.retry.map((arg) =>
      arg === candidate.agentId ? candidate.selector ?? arg : arg))}`,
  ]);
}

/** The Agent or Run with the name that selects it in the app's Agent list,
 * as `selector`. One the list does not hold is returned unchanged. */
export function withSelector(registry, entry) {
  const listed = registry?.state === "available"
    ? registry.agents.find((agent) => agent.id === entry.agentId) : undefined;
  const selector = listed && agentSelector(registry, listed);
  return selector ? { ...entry, selector } : entry;
}

/** The app's Agent list maps a name, project/name, Session or pane to an
 * Agent ID; it never proves that the selected backend owns a runtime for that
 * Agent. An Agent the list places on another backend is not a candidate. */
function clientAgentCandidates(registry, selector, backend) {
  if (registry?.state !== "available") return [];
  const seen = new Set();
  return matchingAgents(registry, selector)
    .filter((agent) => agentMayRunOn(agent, backend) && isDureDomainIdV1(agent.id) &&
      !seen.has(agent.id) && seen.add(agent.id))
    .map((agent) => withSelector(registry, { agentId: agent.id, name: agentDisplayName(agent) ?? null,
      project: typeof agent.project === "string" ? agent.project : null,
      providerId: typeof agent.provider === "string" ? agent.provider : null }));
}

function outsideWorkspace(selector, backend, workspaceId) {
  return { error: { code: "run_not_found",
    message: `No Agent ${selector} on backend ${backend.profile.id} is in workspace ${workspaceId}.` } };
}

/** The Agent a selector names on this backend: `{ run }` when it has a Run
 * record, or `{ agent, observation }` when it has none. An Agent in the app's
 * list comes before the Runs that used its name earlier, because every
 * project reuses the same names. `retry(agentId)` is the command, as
 * arguments, that repeats the caller's request for one exact candidate. With
 * `workspaceId`, only an Agent in that workspace is selected. `narrow` picks
 * among Runs that share a name (selectRunRecord). */
export async function resolveRunAgent({ selector, retry, registry, backend, requestBackend, workspaceId, narrow }) {
  const projected = clientAgentCandidates(registry, selector, backend);
  // Only an ID or a Run name can select a record; a listed Agent has its ID.
  const recordSelector = projected.length === 1 ? projected[0].agentId : selector;
  if (projected.length < 2 && isDureDomainIdV1(recordSelector)) {
    const listed = await listRunRecords({ backend, requestBackend, selector: recordSelector });
    if (listed.error) return { error: listed.error };
    const runs = listed.page.runs.filter((entry) => workspaceId === undefined || entry.workspaceId === workspaceId);
    if (runs.length === 0 && listed.page.runs.length > 0) return outsideWorkspace(selector, backend, workspaceId);
    const selection = await selectRunRecord({ page: { ...listed.page, runs }, selector: recordSelector, retry,
      backend, requestBackend, narrow });
    if (selection.error) return { error: selection.error };
    if (selection.run) return { run: withSelector(registry, selection.run) };
  }
  const resolved = await resolveAgentWithoutRun({ selector, retry, registry, projected, backend, requestBackend });
  return workspaceId === undefined || resolved.error || resolved.agent.workspaceId === workspaceId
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
export async function sessionAgentIds({ sessionId, backend, requestBackend }) {
  if (!backend.profile.expected?.capabilities?.includes(NATIVE_SESSION_RESOLVE_CAPABILITY)) return null;
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: NATIVE_SESSION_RESOLVE_CAPABILITY,
      requiredCapabilities: [NATIVE_SESSION_RESOLVE_CAPABILITY],
      body: { schemaVersion: 1, sessionId },
    }, backend.transportOptions);
  } catch (error) {
    // A backend started before this read keeps resolving Agent IDs only.
    if (error?.code === "backend_transport_capability_missing") return null;
    throw error;
  }
  if (!validSessionResolution(response.result, sessionId)) {
    throw Object.assign(new Error("The backend returned an invalid Session lookup."), { code: "runs_response_invalid" });
  }
  return response.result.agents.map((owner) => owner.agentId);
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

/** The project the Agent this process runs for is in now, or null when there
 * is none or the backend cannot say. */
async function callerProjectId(scope) {
  try {
    const agentId = await callerAgentId(scope);
    if (!agentId) return null;
    const { observation } = await inspectAgentRuntime(scope, agentId);
    const projectId = observation?.projectionContext?.project?.projectId;
    return isDureDomainIdV1(projectId) ? projectId : null;
  } catch {
    return null;
  }
}

/** The name of the Run that started the Agent this process runs for, as its
 * backend records it, or null when there is none or the backend cannot say
 * (an error with a code). Like the dure send header that shows it, it is not
 * an authenticated identity. */
export async function callerRunName(scope) {
  try {
    const agentId = await callerAgentId(scope);
    if (!agentId) return null;
    const listed = await listRunRecords({ ...scope, selector: agentId });
    return listed.page?.runs.find((entry) => entry.agentId === agentId)?.name ?? null;
  } catch (error) {
    if (typeof error?.code !== "string") throw error;
    return null;
  }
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
    const inspected = await Promise.all(candidates.map(async (candidate, index) => ({
      ...candidate,
      state: index < MAX_INSPECTED_CANDIDATES
        ? runtimeStateLabel((await inspect(candidate.agentId)).observation) : "not_inspected",
      retry: retry(candidate.agentId),
    })));
    return { error: { code: "run_selector_ambiguous", candidates: inspected,
      message: `${candidates.length} Agents ${bySession ? "are bound to Session" : "match"} ${selector}. ` +
        "Retry with one of them:" } };
  }
  const candidate = withSelector(registry, candidates[0]);
  const named = candidate.selector ?? candidate.agentId;
  const { observation, error } = direct ?? await inspect(candidate.agentId);
  if (error) return { error };
  if (observation.state === "unmanaged") {
    return { error: { code: "run_not_found", agentId: candidate.agentId, message: bySession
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
  const context = observation.projectionContext;
  return {
    observation,
    agent: {
      agentId: candidate.agentId, name: candidate.name,
      ...(candidate.selector ? { selector: candidate.selector } : {}),
      providerId: context?.agent?.providerId ?? observation.receipt?.providerId ?? candidate.providerId,
      workspaceId: context?.agent?.workspaceId ?? null, projectId: context?.project?.projectId ?? null,
    },
  };
}
