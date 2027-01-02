import { randomUUID } from "node:crypto";
import { onOtherBackend, parseAgentEndOptions, stopCallerFields, unsentChat } from "./agent-remove-command.mjs";
import { backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, agentNamedBackend, agentPlacement, candidateDetails, matchingAgents, placedOnHostOnly }
  from "./client-registry.mjs";
import { exactKeys } from "./contracts/wire-validation.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { listedNow, listedWord, unconfirmedNameBackend } from "./listed-agent-names.mjs";
import { checkedChoice, inspectAgentRuntime, resolveRunAgent, runMatchedByName, uncheckedName, wholeAgentId } from "./run-agent-selection.mjs";
import { formatRunCandidates } from "./run-candidates.mjs";
import { CLOUD_NOT_RESUMABLE, cloudResumeRefusal } from "./run-launch.mjs";
import { shortForm } from "./short-id.mjs";

export const STOP_OPERATION = "agent_runtime.stop";
/** The backend of an Agent that the app's list places nowhere. */
const LOCAL_BACKEND = "local";
/** How the profile catalog says that an ID names no backend. */
const NO_SUCH_PROFILE = new Set(["backend_profiles_selector_invalid", "backend_profiles_selection_not_found"]);

export const AGENT_STOP_HELP = `Usage:
  dure stop <agent-name-or-id> [--target-panel-id ID] [--backend ID] [--keep] [--json]
  dure hmux stop --name <agent-name-or-id> [--target-panel-id ID] [--backend ID] [--keep] [--json]

End one Agent's session and keep the Agent: its name, manager, children, unread
Messages and goal. It stays ended until someone removes it, and
dure runs resume AGENT --confirm-restart starts it again on the same conversation.
Its children go on, and their results wait in its inbox. Its worktree stays
registered to it, so reclaiming the worktree needs dure remove AGENT first.
--keep is the default and is still accepted.
To remove an Agent and its panes for good, use dure remove.
To change an Agent's account, use dure runs switch-account AGENT --account ACCOUNT,
and don't stop it first.
Use project/name for ambiguous names. --backend selects the backend that runs the Agent
when the app's Agent list doesn't place it.
JSON uses dure.agent-stop/v1. Exit 0 means stopped; exit 1 means refused or failed.`;

export const parseAgentStopCommand = (args) =>
  parseAgentEndOptions(args, { command: "stop", help: AGENT_STOP_HELP, flags: { "--keep": "keep" } });

const refusal = (code, message, details) => Object.assign(new Error(message), { code, ...details });

/** The one Agent in the app's list that a selector means, undefined when the
 * list names none, and the backend to ask: the one the list places it on, or
 * this computer's for an Agent it places nowhere, unless --backend names one.
 * Throws when the list leaves open which Agent a name or a pane means. */
function listedTarget({ selector, targetPanelId, registry, backendId, retry }) {
  const inPane = targetPanelId && agentsInPane(registry, targetPanelId);
  const listed = matchingAgents(registry, selector).filter((agent) => !inPane || inPane.has(agent.id));
  if (inPane && listed.length === 0) {
    throw refusal("agent_not_in_pane", `The app's list shows no Agent ${selector} in pane ${targetPanelId}. Nothing was stopped.`);
  }
  const onBackend = (agent) => backendId === undefined || (agentPlacement(agent) ?? LOCAL_BACKEND) === backendId;
  const here = listed.filter(onBackend);
  if (here.length > 1) throw ambiguous(selector, listed, retry);
  if (here.length === 1) return { agent: here[0], backendId: backendId ?? agentPlacement(here[0]) ?? LOCAL_BACKEND };
  // A pane means the Agent it shows, and no other of that name.
  if (inPane) throw onOtherBackend(listed[0], backendId);
  // Listed only on other backends than --backend, which may still run one the
  // list doesn't place there.
  return { elsewhere: listed, backendId };
}

/** The IDs of the Agents a pane shows. The app names one that has no pane by
 * agent:<agent-id>; a saved pane with such an ID may show another one by now. */
function agentsInPane(registry, targetPanelId) {
  const shown = matchingAgents(registry, targetPanelId).map((agent) => agent.id);
  return new Set(shown.length === 0 && targetPanelId.startsWith("agent:") ? [targetPanelId.slice("agent:".length)] : shown);
}

const ambiguous = (selector, listed, retry) =>
  refusal("run_selector_ambiguous", `${listed.length} Agents match ${selector}. Retry with one of them:`, {
    candidates: listed.map((agent) => ({ agentId: agent.id, name: agentDisplayName(agent) ?? null,
      project: typeof agent.project === "string" ? agent.project : null,
      providerId: typeof agent.provider === "string" ? agent.provider : null, state: "not_inspected",
      ...candidateDetails(agent),
      retry: retry(agent.id, agentNamedBackend(agent)) })) });

/** The Agent a selector names, on the backend that runs it, by its exact ID
 * from here on: a name could mean another Agent to the next reader. `agent` is
 * undefined, with the reason in `error`, when that backend runs none, and
 * `backend` is undefined when no backend runs the Agent at all. */
async function stopTarget({ listed, selector, byPane, scopedBackend, registry, resolveBackend, requestBackend, retry }) {
  const { elsewhere = [], backendId } = listed;
  let entry = listed.agent;
  let known = entry && { id: entry.id, name: agentDisplayName(entry) ?? selector };
  let backend;
  try {
    backend = await resolveBackend(backendId);
    if (!backend?.profile || backend.error) throw backend?.error ?? new Error("No backend is available.");
  } catch (error) {
    if (entry && placedOnHostOnly(entry) && NO_SUCH_PROFILE.has(error?.code)) {
      const name = byPane ? null : listedWord(entry, selector);
      const unconfirmed = name && unconfirmedNameBackend(registry, { agent: entry });
      if (unconfirmed) {
        const refused = uncheckedName(entry, name, (agentId) => retry(agentId, undefined), unconfirmed.backend);
        throw refusal(refused.code, refused.message);
      }
      return known;
    }
    throw error;
  }
  if (entry && !byPane) {
    const choice = await checkedChoice({ selector, agent: entry, registry,
      backend: scopedBackend ? backend : undefined, requestBackend, resolveBackend: async () => backend, strict: true,
      retry: (agentId) => retry(agentId, backend.profile.id) });
    if (choice.error) throw refusal(choice.error.code, choice.error.message, { candidates: choice.error.candidates });
    if (!choice.agent) entry = known = undefined;
  }
  const resolved = await resolveRunAgent({ selector: entry?.id ?? selector, registry, backend, requestBackend,
    strict: !byPane && !entry, retry: (agentId) => retry(agentId, backend.profile.id) });
  if (!byPane && !entry && !scopedBackend && resolved.run && runMatchedByName(resolved.run, selector)) {
    const unconfirmed = unconfirmedNameBackend(registry);
    if (unconfirmed) {
      const refused = uncheckedName({ id: resolved.run.agentId }, selector, (agentId) => retry(agentId, backend.profile.id), unconfirmed.backend);
      throw refusal(refused.code, refused.message);
    }
  }
  const found = resolved.run ?? resolved.agent;
  // The list's Agent, and no Run that has its ID for a name.
  const exact = entry?.id ?? elsewhere.find(({ id }) => id === selector)?.id;
  const agent = found && (exact === undefined || found.agentId === exact) ? found : undefined;
  if (elsewhere.length > 0 && !agent && (resolved.error?.code ?? "run_not_found") === "run_not_found") {
    throw elsewhere.length > 1 ? ambiguous(selector, elsewhere, retry) : onOtherBackend(elsewhere[0], backend.profile.id);
  }
  if (["partial", "invalid"].includes(registry?.state) &&
      (entry ? entry.id !== selector : resolved.run && ![resolved.run.agentId, resolved.run.operationId].includes(selector))) {
    throw refusal("agent_list_incomplete", `The app's Agent list couldn't be read in full, so ${selector} may mean another ` +
      "Agent. Use its exact Agent ID, as dure ls --json lists it.");
  }
  return { backend, agent, error: agent ? undefined : resolved.error ?? { code: "run_not_found",
      message: `No Agent on backend ${backend.profile.id} matches ${selector}.` },
    id: agent?.agentId ?? known?.id, name: agent?.name ?? known?.name ?? selector };
}

const failureOf = (error, backend) => isBackendRequestError(error) ? backendRequestFailure(error, backend?.profile)
  : { code: error.code ?? "agent_stop_failed", message: error.message, ...(error.candidates ? { candidates: error.candidates } : {}) };

/** Ends one Agent's session and keeps the Agent. `backendId` is the --backend
 * given. */
export async function collectAgentStop({ selector, targetPanelId, registry, backendId,
  resolveBackend: selectBackend, requestBackend = performBackendProfileRequest,
  environment = process.env, identify }) {
  // One stop selects each backend once, however many of its steps ask.
  const selected = new Map();
  const resolveBackend = (id) => {
    if (!selected.has(id)) selected.set(id, Promise.resolve().then(() => selectBackend(id)));
    return selected.get(id);
  };
  const base = { apiVersion: "dure.agent-stop/v1" };
  const refuse = (error, details = {}) => ({ ...base, ok: false, ...details, error });
  const on = (backend) => (backend ? ["--backend", backend] : []);
  const retry = (agentId, backend) => ["stop", agentId, ...on(backend)];
  // The list's Agents go by the names kept now by their backends: --backend
  // when given, otherwise every backend the list places Agents on. A pane
  // means the Agent it shows, by the list alone.
  const now = targetPanelId ? registry : await listedNow({
    registry,
    selector,
    requestBackend,
    ...(backendId !== undefined
      ? { backend: await resolveBackend(backendId).catch((error) => ({ error })) }
      : { backendOf: (listedAgent) => resolveBackend(listedAgent ? agentPlacement(listedAgent) ?? LOCAL_BACKEND : undefined) }),
  });
  // A beginning becomes the whole ID it selects, and a word that names one
  // Agent and begins another's ID selects neither, as for dure remove. With
  // the list read in part, any selector but an exact ID is refused below.
  const whole = targetPanelId || !shortForm(selector) || ["partial", "invalid"].includes(now?.state) ? {}
    : await resolveBackend(backendId).then((backend) => wholeAgentId({ selector, registry: now, backend, requestBackend,
      retry: (agentId) => retry(agentId, backendId) })).catch(() => ({}));
  if (whole.error) return refuse(whole.error);
  selector = whole.agentId ?? selector;
  let target;
  try {
    const listed = listedTarget({ selector, targetPanelId, registry: now, backendId, retry });
    target = await stopTarget({ listed, selector, byPane: Boolean(targetPanelId),
      scopedBackend: backendId !== undefined, registry: now, resolveBackend, requestBackend, retry });
  } catch (error) {
    return refuse(failureOf(error));
  }
  const { backend, agent, error, id, name } = target;
  const named = id && { agent: { id, name } };
  if (!backend) {
    return refuse({ code: "agent_not_on_backend",
      message: `No Dure backend runs ${name}, so it can't be stopped and kept. Use dure remove to remove it.` }, named);
  }
  return agent ? keepAgent({ backend, requestBackend, base, refuse, named, on, agent, environment, identify }) : refuse(error);
}

/** End exactly the Agent already checked by the caller. Only a complete
 * receipt confirms the stop, even if the connection failed after delivery. */
export async function stopAndKeepAgent({ backend, requestBackend, environment, identify }, id) {
  try {
    const stopCaller = await stopCallerFields(backend, { environment, identify });
    const { result } = await requestBackend(backend.profile, {
      requestId: `stop-keep-${randomUUID()}`,
      operation: STOP_OPERATION,
      requiredCapabilities: [STOP_OPERATION, ...stopCaller.capabilities],
      body: { schemaVersion: 1, agentId: id, ...stopCaller.body },
    }, backend.transportOptions);
    if (!exactKeys(result, ["schemaVersion", "stopped"]) || result.schemaVersion !== 1 || result.stopped !== true) {
      return { code: "agent_stop_response_invalid", message: "The backend did not return a stop receipt. Inspect the " +
        "Agent before retrying." };
    }
    return null;
  } catch (failure) {
    return failureOf(failure, backend);
  }
}

/** Ends the session of an Agent that still exists. The backend answers a stop
 * of a removed Agent with the removal it recorded, which keeps nothing. */
async function keepAgent({ backend, requestBackend, base, refuse, named, on, agent, environment, identify }) {
  const { id, name } = named.agent;
  const resume = ["runs", "resume", id, ...on(backend.profile.id)];
  try {
    const { observation, error } = await inspectAgentRuntime({ backend, requestBackend }, id);
    if (error) return refuse(error, named);
    if (observation.state === "closed" && observation.closedBy === "agent_removal") {
      return refuse({ code: "agent_already_removed", message: `${name} was removed, so there is no Agent to keep. ` +
        `To continue its conversation in a new Agent, see ${dureCommandLine(resume)}.` }, named);
    }
    if (observation.state === "closed" && observation.closedBy === undefined) {
      return refuse({ code: "agent_already_ended", message: `${name}'s session had already ended, and this backend is too old ` +
        "to say whether the Agent was kept or removed." }, named);
    }
    const errorOnStop = await stopAndKeepAgent({ backend, requestBackend, environment, identify }, id);
    if (errorOnStop) return refuse(errorOnStop, named);
    const refused = await cloudResumeRefusal({ run: agent, backend, requestBackend }, observation, { stopping: true });
    const chat = observation.targetInteractionProfile === "structured_protocol" && observation.deferredTarget?.state === "requested"
      ? await unsentChat({ backend, requestBackend }, id, observation) : undefined;
    return { ...base, ok: true, kept: true, ...named, ...(chat && { unsent: { queued: chat.queued, draft: false } }), next: { ...(!refused && { resume: [...resume, "--confirm-restart"] }),
      remove: ["remove", id, ...on(backend.profile.id), "--yes"] } };
  } catch (failure) {
    return refuse(failureOf(failure, backend), named);
  }
}

export function formatAgentStopReport(report, name) {
  if (!report.ok) {
    return [`${report.error?.code ?? "agent_stop_failed"}: ${report.error?.message ?? "Agent stop failed"}`,
      ...formatRunCandidates(report.error?.candidates, { short: true, besides: [name] })].join("\n");
  }
  const label = report.agent?.name ?? name;
  const command = (words) => dureCommandLine(words);
  const queued = report.unsent?.queued;
  const waiting = queued === null ? ["Could not check how many messages are waiting."] :
    queued > 0 ? [`${queued} ${queued === 1 ? "message is" : "messages are"} waiting for the Chat to run again.`] : [];
  return [`${label} stopped. The Agent is kept, with its manager, children, goal and unread messages.`,
    ...waiting,
    report.next.resume ? `Start it again: ${command(report.next.resume)}` : CLOUD_NOT_RESUMABLE,
    `Remove it: ${command(report.next.remove)}`].join("\n");
}
