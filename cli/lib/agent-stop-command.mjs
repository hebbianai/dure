import { randomUUID } from "node:crypto";
import { collectAgentRemoval, formatAgentRemovalReport, parseAgentEndOptions, stopCallerFields } from "./agent-remove-command.mjs";
import { describeAgentStake, readAgentStake } from "./agent-stake.mjs";
import { backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, agentNamedBackend, agentPlacement, candidateDetails, matchingAgents, placedOnHostOnly }
  from "./client-registry.mjs";
import { exactKeys } from "./contracts/wire-validation.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { listedNow, listedWord, unconfirmedNameBackend } from "./listed-agent-names.mjs";
import { checkedChoice, inspectAgentRuntime, resolveRunAgent, runMatchedByName, uncheckedName, wholeAgentId } from "./run-agent-selection.mjs";
import { CLOUD_NOT_RESUMABLE, cloudResumeRefusal } from "./run-launch.mjs";
import { shortForm } from "./short-id.mjs";

/** The month from which a plain `dure stop` keeps the Agent (#2424). */
const STOP_KEEPS_AGENT_FROM = "2027-01";
const FROM_MONTH = new Intl.DateTimeFormat("en", { month: "long", year: "numeric", timeZone: "UTC" })
  .format(new Date(`${STOP_KEEPS_AGENT_FROM}-01T00:00:00Z`));
export const STOP_OPERATION = "agent_runtime.stop";
/** The backend of an Agent that the app's list places nowhere. */
const LOCAL_BACKEND = "local";
/** How the profile catalog says that an ID names no backend. */
const NO_SUCH_PROFILE = new Set(["backend_profiles_selector_invalid", "backend_profiles_selection_not_found"]);

export const AGENT_STOP_HELP = `Usage:
  dure stop <agent-name-or-id> --keep [--target-panel-id ID] [--backend ID] [--json]
  dure stop <agent-name-or-id> [--target-panel-id ID] [--backend ID] --yes [--json]
  dure hmux stop --name <agent-name-or-id> [--keep] [--target-panel-id ID] [--backend ID] [--yes] [--json]

With --keep, end one Agent's session and keep the Agent: its name, manager, children,
unread Messages and goal. It is listed under Ended until someone removes it, and
dure runs resume AGENT --confirm-restart starts it again on the same conversation. Its
children go on, and their results wait in its inbox. Its worktree stays registered to
it, so reclaiming the worktree needs dure remove AGENT first.
Without --keep, this still removes the Agent, as dure remove does. From ${FROM_MONTH},
dure stop keeps the Agent. Use dure remove to remove one; it takes the same options
and returns the same receipt. Until then a plain stop is refused for an Agent that
manages others, has an open goal or has unread Messages, and says which.
To change an Agent's account, use dure runs switch-account AGENT --account ACCOUNT,
and don't stop it first.
Use project/name for ambiguous names. --backend selects the backend that runs the Agent
when the app's Agent list doesn't place it.
JSON uses dure.agent-stop/v1; a plain stop carries the change as notice. Exit 0 means
stopped; exit 1 means refused or failed.`;

export const parseAgentStopCommand = (args) =>
  parseAgentEndOptions(args, { command: "stop", help: AGENT_STOP_HELP, flags: { "--keep": "keep" } });

const NOTICE = { code: "agent_stop_will_keep_agent", month: STOP_KEEPS_AGENT_FROM,
  message: `From ${FROM_MONTH}, dure stop keeps the Agent. Use dure remove to remove it.` };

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

function onOtherBackend(agent, backendId) {
  const placed = agentNamedBackend(agent);
  return refusal("agent_on_other_backend", `${agentDisplayName(agent) ?? agent.id} doesn't run on backend ${backendId}. ` +
    `Repeat the command ${placed ? `with --backend ${placed}` : "without --backend"}.`);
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

/** Ends one Agent's session and keeps the Agent, or, for a plain stop until
 * STOP_KEEPS_AGENT_FROM, removes it unless that would lose something.
 * `backendId` is the --backend given. */
export async function collectAgentStop({ selector, targetPanelId, keep = false, registry, appServer, backendId,
  resolveBackend: selectBackend, requestApp, requestBackend = performBackendProfileRequest,
  environment = process.env, identify }) {
  // One stop selects each backend once, however many of its steps ask.
  const selected = new Map();
  const resolveBackend = (id) => {
    if (!selected.has(id)) selected.set(id, Promise.resolve().then(() => selectBackend(id)));
    return selected.get(id);
  };
  const base = { apiVersion: "dure.agent-stop/v1", ...(keep ? {} : { notice: NOTICE }) };
  const refuse = (error, details = {}) => ({ ...base, ok: false, ...details, error });
  const on = (backend) => (backend ? ["--backend", backend] : []);
  const retry = (agentId, backend) => ["stop", agentId, ...(keep ? ["--keep"] : []), ...on(backend), ...(keep ? [] : ["--yes"])];
  /** The commands for this exact Agent, on the backend asked about it. A name
   * gets none: the app could take it for another Agent than the one meant. */
  const commands = (id, backend) => ({ keep: ["stop", id, "--keep", ...on(backend)], remove: ["remove", id, ...on(backend), "--yes"] });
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
  let listed;
  let target;
  try {
    listed = listedTarget({ selector, targetPanelId, registry: now, backendId, retry });
    target = await stopTarget({ listed, selector, byPane: Boolean(targetPanelId),
      scopedBackend: backendId !== undefined, registry: now, resolveBackend, requestBackend, retry });
  } catch (error) {
    const failure = failureOf(error);
    if (keep || !isBackendRequestError(error)) return refuse(failure);
    return listed?.agent ? refuse(unchecked(failure), { next: commands(listed.agent.id, listed.backendId) })
      : refuse(unchecked(failure, NAME_THE_ID));
  }
  const { backend, agent, error, id, name } = target;
  const named = id && { agent: { id, name } };
  if (keep) {
    if (!backend) return refuse({ code: "agent_not_on_backend", message: `No Dure backend runs ${name}, so it can't be stopped and kept.` }, named);
    return agent ? keepAgent({ backend, requestBackend, base, refuse, named, on, agent, environment, identify }) : refuse(error);
  }
  const next = commands(id, backend?.profile.id);
  // Nothing in the list or on the backend has this name, or only a Run whose
  // Agent couldn't be read does.
  if (!id) return refuse(error.candidates || error.code === "run_not_found" ? error : unchecked(error, NAME_THE_ID));
  if (error && error.code !== "run_not_found") return error.candidates ? refuse(error) : refuse(unchecked(error), { ...named, next });
  let stake = null;
  if (backend) {
    try {
      stake = await readAgentStake({ agentId: id, backend, requestBackend });
    } catch (failure) {
      return refuse(unchecked(failureOf(failure, backend)), { ...named, next });
    }
    const atStake = stake && describeAgentStake(stake);
    if (atStake) {
      return refuse({ code: "agent_stop_would_lose", message: `${name} ${atStake}. Removing it would lose ` +
        "that, so nothing was stopped." }, { ...named, stake, next });
    }
  }
  // The Agent just checked, and no other, by its ID.
  return { ...await collectAgentRemoval({ selector: id, targetPanelId, appServer, requestApp, requestBackend,
    command: "stop", environment, identify,
    targetKnownLocal: backend ? backend.profile?.transport?.kind === "local" : undefined,
    resolveBackend: async () => backend ?? resolveBackend(undefined) }), notice: NOTICE,
    ...(stake === null ? { stakeUnknown: backend ? "backend_too_old" : "no_backend" } : {}) };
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
    return { ...base, ok: true, kept: true, ...named, next: { ...(!refused && { resume: [...resume, "--confirm-restart"] }),
      remove: ["remove", id, ...on(backend.profile.id), "--yes"] } };
  } catch (failure) {
    return refuse(failureOf(failure, backend), named);
  }
}

/** For a refusal that knows the Agent only by the name it was given. */
const NAME_THE_ID = " To end only its session or to remove it, use its exact Agent ID with dure stop --keep or dure remove.";

const unchecked = ({ code, message }, advice = "") => ({ code: "agent_stop_unchecked", cause: code,
  message: `Dure couldn't check whether this Agent manages others, has an open goal or has unread messages (${message ?? code}), ` +
    `so nothing was stopped.${advice}` });

const STAKE_UNKNOWN = {
  backend_too_old: "This backend is too old to say whether the Agent managed others, had an open goal or had unread messages.",
  no_backend: "No Dure backend ran this Agent, so Dure couldn't check whether it managed others, had an open goal or had unread messages.",
};

export function formatAgentStopReport(report, name) {
  const label = report.agent?.name ?? name;
  const command = (words) => dureCommandLine(words);
  if (report.ok && report.kept) return [`${label} stopped. The Agent is kept, with its manager, children, goal and unread messages.`,
    report.next.resume ? `Start it again: ${command(report.next.resume)}` : CLOUD_NOT_RESUMABLE,
    `Remove it: ${command(report.next.remove)}`].join("\n");
  if (report.next) return [`${report.error.code}: ${report.error.message}`,
    `End only its session and keep it: ${command(report.next.keep)}`,
    `Remove it anyway: ${command(report.next.remove)}`].join("\n");
  return [formatAgentRemovalReport(report, name), ...(report.stakeUnknown ? [STAKE_UNKNOWN[report.stakeUnknown]] : []),
    ...(report.ok && report.notice ? [report.notice.message] : [])].join("\n");
}
