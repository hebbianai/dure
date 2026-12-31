// `dure backend remove <ID>`: what removing the backend profile <ID> reaches
// would stop, remove and leave (#2245). Only --stop-agents prepares the
// server for a new plan. Removing it still takes a separate confirmation.
//
// Two sources, each the owner of what it says: the server's account, read by
// one fixed script over the profile's own SSH connection, and the backend
// itself, asked for its agents, schedules, phones and teams as every other
// command asks. What can't be read is said to be unknown. Anything a person
// could lose without being told is then a refusal, never a gap in the list.

import { backendProfileAddErrorReport, withPinnedProfileHost } from "./backend-profile-add.mjs";
import { hostText } from "./backend-install-host.mjs";
import {
  HOST_RELEASES_SCRIPT,
  HOST_REMOVE_FACTS_SCRIPT,
  parseInstalledReleases,
  parseRemoveFacts,
} from "./backend-remove-host.mjs";
import { STOP_OPERATION, stopAndKeepAgent } from "./agent-stop-command.mjs";
import { agentsInSession, placedOnHostOnly } from "./client-registry.mjs";
import { agentRuntimeChatBinding, agentRuntimeTerminalSession } from "./contracts/agent-runtime.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { inspectAgentRuntime, NATIVE_SESSION_RESOLVE_CAPABILITY, sessionAgentIds } from "./run-agent-selection.mjs";
import { sameGeneration } from "./session-runtime-projection.mjs";
import { activeSchedules, pauseSchedules, runningAmong, shown, whatStops } from "./backend-stops.mjs";
import { worktreesWithWork } from "./backend-remove-worktrees.mjs";
import { loadBackendProfiles, reachesSshDestination } from "./backend-profiles.mjs";
import { describeSshFailure, isExplained } from "./backend-ssh-dial.mjs";
import { SSH_STDIN_SHELL } from "./backend-transport.mjs";

const API_VERSION = "dure.backend-remove/v1";
// `du` over a large ~/.dure takes a while on a slow disk.
const FACTS_DEADLINE_MS = 120_000;
const MAX_FACTS_BYTES = 64 * 1024;
// It reads every byte of every release there, and what runs on the server.
const RELEASES_DEADLINE_MS = 120_000;
const MAX_RELEASES_BYTES = 4 * 1024 * 1024;
// As long as the session and schedule listings allow a request to take.
const REQUEST_DEADLINE_MS = 10_000;
const STOP_CAPABILITIES = [NATIVE_SESSION_RESOLVE_CAPABILITY, "agent_runtime.projection.inspect", STOP_OPERATION,
  "schedule.show", "schedule.put"];
const RUNS_CAPABILITY = "agent_spawn.list";
/** Names are read for this many agents, and for this long: the plan is whole
 * without them. */
const MAX_NAMED_AGENTS = 16;
const NAMES_AT_ONCE = 4;
const NAMES_DEADLINE_MS = 10_000;
/** The report in words names this many worktrees. */
const MAX_LISTED_WORKTREES = 10;

const MESSAGES = Object.freeze({
  backend_remove_ssh_failed:
    "that server can't be reached, so nothing there was removed or changed",
  backend_remove_host_unreadable:
    "what Dure has on that server couldn't be read whole, so nothing can be planned. Try again",
  backend_remove_host_unsupported: "only a Linux server's backend can be removed this way",
  backend_remove_nothing_there:
    "there is no Dure backend on that server any more. dure profiles remove <ID> forgets it on this computer",
  backend_remove_not_installed:
    "a backend answers there, but dure backend install didn't put it there, so this can't tell what belongs to it",
  backend_remove_app_installed:
    "the Dure app is or was used in that account, and the app would start its backend again. Remove the app there " +
    "first, and its folder if that is still there",
  backend_remove_other_backend:
    "the backend there isn't the one this profile pinned, or has changed since. Pin it again with dure backend " +
    "repin <ID>, then look again",
  backend_remove_backend_silent:
    "its backend doesn't answer, so agents may be running there that can't be listed. dure backend update <ID> starts one that " +
    "stopped, and says so when it hangs; then look again",
  backend_remove_hung:
    "an earlier removal told its backend to stop, and it still runs without answering, so agents may be running. " +
    "dure backend previous on that server shows it, and how to end it",
  backend_remove_release_broken:
    "an earlier removal stopped halfway, and the Dure release that has to go on with it is missing there or broken. " +
    "dure backend update <ID> puts one there; then look again",
  backend_remove_folder_linked:
    "a folder on the way to Dure's files is a link there, and Dure deletes nothing behind one. Put the folder itself " +
    "in the link's place, then look again",
  backend_remove_refused: "the server refused, and nothing was removed",
  backend_remove_unknown: "some of what is there couldn't be read, so it can't be told what would stop or go",
  backend_remove_token_invalid: "that isn't the token of a plan. Look at the plan first: dure backend remove <ID>",
  backend_remove_token_expired: "that plan is older than ten minutes. Look at it again: dure backend remove <ID>",
  backend_remove_token_spent: "that plan was carried out, or tried, already. Look at it again: dure backend remove <ID>",
  backend_remove_plan_changed: "the server has changed since that plan, so nothing was removed. Look at it again",
  backend_remove_host_busy: "Dure is being installed or removed on that server right now. Try again in a moment",
  backend_remove_stopped:
    "the removal stopped before it was through, and can be run again: it goes on from what is left",
  backend_remove_team_hosted: "that backend hosts a team, whose members would lose it",
  backend_remove_update_first:
    "the Dure release there is too old to be removed safely. Update it with dure backend update <ID>, then look again",
  // Those that the app runs there over SSH, without the backend, are counted
  // too: they share one folder of sessions with the backend's.
  backend_remove_agents_running:
    "agents are running there, or may be. Stop them first: dure stop <AGENT> --keep --backend <ID> stops one that the " +
    "backend runs and keeps it for reading. Those that the app runs there over SSH count too; stop them in the app",
});

export class BackendRemoveError extends Error {
  /** `step` is the last one a removal began, `reason` the server's code,
   * `lost` what the backend has lost by then, with the commands that bring it
   * back, and `then` the same in sentences of its own. */
  constructor(code, { detail, step, reason, lost, then, profileId, message = sentence(code, detail, profileId), ...options } = {}) {
    super(then ? `${message}. ${then}` : message, options);
    this.code = code;
    this.step = step;
    this.reason = reason;
    this.lost = lost;
    this.name = "BackendRemoveError";
  }
}

/** The message, its commands ready to run where `profileId` is given. */
const sentence = (code, detail, profileId = "<ID>") => {
  const message = MESSAGES[code].replaceAll("<ID>", () => profileId);
  return detail ? `${message} (${detail})` : message;
};

const refusal = (code, detail) => ({ code, detail });

async function readFacts(host) {
  const exchange = await host.run(SSH_STDIN_SHELL, Buffer.from(HOST_REMOVE_FACTS_SCRIPT, "utf8"), {
    deadlineMs: FACTS_DEADLINE_MS,
    maxResponseBytes: MAX_FACTS_BYTES,
  });
  if (exchange?.kind !== "success") {
    if (isExplained(exchange)) {
      throw new BackendRemoveError("backend_remove_ssh_failed", {
        message: `Nothing was removed or changed there. ${describeSshFailure(exchange)}`,
      });
    }
    // ssh ends with 255 when it got no connection. A script that took too long
    // or wrote too much ran on a server it did reach.
    const reached =
      exchange?.kind === "timeout" ||
      exchange?.kind === "output_limit" ||
      (exchange?.kind === "nonzero" && exchange.code !== 255);
    throw new BackendRemoveError(
      reached ? "backend_remove_host_unreadable" : "backend_remove_ssh_failed",
      { detail: describeSshFailure(exchange) },
    );
  }
  const facts = parseRemoveFacts(exchange.stdout);
  if (facts === null) throw new BackendRemoveError("backend_remove_host_unreadable");
  return facts;
}

/** `facts` with the releases as the release in use there tells them, which is
 * what a removal goes by. One from before it could leaves them as the script
 * found them. */
async function withReleases(facts, host) {
  const none = { leftovers: [], keptReleases: [], listsReleases: true };
  if (facts.system !== "Linux") return { ...facts, ...none };
  if (facts.current !== "works") {
    const leftovers = [...facts.aside, ...facts.leftovers, ...facts.deleting];
    return { ...facts, ...none, leftovers, listsReleases: false };
  }
  const exchange = await host.run(SSH_STDIN_SHELL, Buffer.from(HOST_RELEASES_SCRIPT, "utf8"), {
    deadlineMs: RELEASES_DEADLINE_MS,
    maxResponseBytes: MAX_RELEASES_BYTES,
  });
  const told =
    exchange?.kind === "success"
      ? parseInstalledReleases(exchange.stdout)
      : { unread: `the installed releases: ${describeSshFailure(exchange)}` };
  if (told?.unread) return { ...facts, ...none, unread: [...facts.unread, told.unread] };
  return { ...facts, ...none, ...told, listsReleases: told !== null };
}

/** The code the backend refused with, or the transport's own. */
const codeOf = (error) => error?.details?.code ?? error?.code;

/** The refusals of an answer that isn't from the backend as it was pinned. */
const NOT_AS_PINNED = new Set([
  "backend_transport_backend_mismatch",
  "backend_transport_capability_missing",
  "backend_transport_generation_mismatch",
  "backend_transport_protocol_incompatible",
]);

/** Whether the backend this profile pins answers now, and then the profile as
 * it stands: with the capabilities the backend declares now, not those it had
 * when it was pinned, so that nothing it does goes unasked. */
async function askedBackend(host) {
  try {
    const { backend } = await host.request(
      host.profile,
      { operation: "backend.ping", body: { schemaVersion: 1 } },
      { deadlineMs: REQUEST_DEADLINE_MS },
    );
    const expected = { ...host.profile.expected, capabilities: backend.capabilities };
    return { state: "answers", profile: { ...host.profile, expected } };
  } catch (error) {
    return { state: NOT_AS_PINNED.has(codeOf(error)) ? "replaced" : "silent" };
  }
}

/** The unique owner, independent of any name or Run. An app's SSH-only
 * terminal shares the census but has no binding on this backend. */
async function sessionOwner({ profile, request }, { sessionId, workspaceId, chatRuntime }, deadlineMs) {
  if (chatRuntime) return chatRuntime.agentId;
  const ids = await sessionAgentIds({
    backend: { profile, transportOptions: { deadlineMs } }, requestBackend: request,
    sessionId, workspaceId, requireComplete: true,
  });
  return ids?.length === 1 ? ids[0] : null;
}

/** The name its Run gave the agent of `session`, or null where it has none or
 * it can't be read: an agent the app started has no Run there. */
async function agentName({ profile, request }, session, deadlineMs) {
  try {
    const agentId = await sessionOwner({ profile, request }, session, deadlineMs);
    if (!agentId) return null;
    const { result: listed } = await request(profile, {
      operation: RUNS_CAPABILITY, body: { schemaVersion: 1, selector: agentId }, requiredCapabilities: [RUNS_CAPABILITY],
    }, { deadlineMs });
    const run = listed?.runs?.find((entry) => entry?.agentId === agentId);
    return run?.agentNameSupplied === true && typeof run.name === "string" ? shown(run.name) : null;
  } catch {
    return null;
  }
}

/** The agents' names, by session, as far as the time for them goes. The
 * listing names a Chat's agent itself; only the others are asked for. */
async function agentNames(backend, sessions) {
  const names = new Map(sessions.flatMap(({ sessionId, chatRuntime }) =>
    chatRuntime?.name ? [[sessionId, shown(chatRuntime.name)]] : []));
  const { capabilities } = backend.profile.expected;
  if (![NATIVE_SESSION_RESOLVE_CAPABILITY, RUNS_CAPABILITY].every((name) => capabilities.includes(name))) return names;
  const end = Date.now() + NAMES_DEADLINE_MS;
  const waiting = sessions.filter(({ sessionId }) => !names.has(sessionId)).slice(0, MAX_NAMED_AGENTS);
  const read = async () => {
    for (let session = waiting.shift(); session; session = waiting.shift()) {
      const left = end - Date.now();
      if (left <= 0) return;
      names.set(session.sessionId, await agentName(backend, session, Math.min(left, REQUEST_DEADLINE_MS)));
    }
  };
  await Promise.all(Array.from({ length: NAMES_AT_ONCE }, read));
  return names;
}

const asAgent = (session, name, registry) => ({
  ...(agentsInSession(registry, session.sessionId).some(placedOnHostOnly) && { overSsh: true }),
  sessionId: shown(session.sessionId),
  name: name ?? null,
  provider: shown(session.provider.id),
  cwd: session.cwd ? shown(session.cwd) : null,
  stateKnown: session.liveness.state === "alive",
});

/** Whether the pinned backend answers, and what it says is there. */
async function askBackend(host, registry) {
  const { state, profile } = await askedBackend(host);
  if (state !== "answers") return { backend: state, ...UNASKED };
  const backend = { profile, request: host.request };
  const { sessions, schedules, enabled, phones, teams, hubOff } = await whatStops(backend);
  const running = sessions && runningAmong(sessions);
  const [names, worktrees] = await Promise.all([
    agentNames(backend, running ?? []),
    // An ended session has no folder any more; its project still has.
    worktreesWithWork(host, backend, (running ?? []).flatMap(({ cwd }) => cwd ?? [])),
  ]);
  return {
    backend: state,
    targets: { backend, running, enabled },
    /** What stops with the backend, each list null when it can't be read. */
    stops: {
      agents: running && running.map((session) => asAgent(session, names.get(session.sessionId), registry)),
      schedules,
      phones,
      teams,
    },
    hubOff,
    worktrees,
  };
}

/** What stops with a backend that has stopped already. */
const NOTHING_STOPS = Object.freeze({ agents: [], schedules: [], phones: [], teams: [] });

/** A backend that doesn't answer, or isn't the pinned one, says nothing. */
const UNASKED = Object.freeze({
  stops: { agents: null, schedules: null, phones: null, teams: null },
  hubOff: null,
  worktrees: null,
});

/** How much is left of a removal that was cut off after its backend had
 * stopped: the "rest", which the release in use goes on with, also when it has
 * to be put back first, or only "files" to delete, when it is gone. "broken" is
 * one that still had more to do when its release went missing. */
function whatIsLeft({ current, aside, commands, service, settings, folders, chatRuntime }) {
  if (current === "works" || aside.some(({ name }) => name === current)) return "rest";
  // Only a release that works removes these, and by then they are gone.
  return commands.length === 0 && !service && settings.length === 0 && folders.length === 0 && chatRuntime === null
    ? "files"
    : "broken";
}

/** The releases of a server whose own can't list them now, as its removal was
 * cut off while it deleted them: what goes is marked, and of the others nobody
 * can say what uses them until its release works again. */
function unlistedReleases(facts, found, continues) {
  const isOwn = ({ name }) => continues === "rest" && name === found.current;
  const others = [...found.releases, ...found.aside.filter((release) => !isOwn(release)), ...found.leftovers];
  return {
    ...facts,
    releases: found.aside.filter(isOwn).slice(0, 1).map((release) => ({ ...release, processes: 0 })),
    leftovers: found.deleting,
    keptReleases: others.map((release) => ({ ...release, uses: [{ use: "untold", by: [] }], changed: false })),
  };
}

/** Why the backend can't be removed now, the first reason a person has to
 * deal with; null when it could be. */
function refusalOf(facts, backend, { stops, hubOff }, continues) {
  if (facts.system !== "Linux") {
    return refusal("backend_remove_host_unsupported", facts.system ?? "an unknown system");
  }
  if (facts.app) return refusal("backend_remove_app_installed", facts.app);
  if (facts.unread.length > 0) return refusal("backend_remove_unknown", facts.unread.join(", "));
  if (facts.linked.length > 0) return refusal("backend_remove_folder_linked", facts.linked.join(", "));
  if (continues === "broken") return refusal("backend_remove_release_broken");
  if (continues !== null) return null;
  if (!facts.current && facts.commands.length === 0 && !facts.service) {
    return refusal(backend === "silent" ? "backend_remove_nothing_there" : "backend_remove_not_installed");
  }
  if (backend === "replaced") return refusal("backend_remove_other_backend");
  if (facts.waits) return refusal("backend_remove_hung");
  if (backend === "silent") return refusal("backend_remove_backend_silent");
  const unlisted = Object.keys(stops).filter((kind) => stops[kind] === null);
  if (unlisted.length > 0) return refusal("backend_remove_unknown", `not listed: ${unlisted.join(", ")}`);
  if (stops.teams.length > 0) return refusal("backend_remove_team_hosted", stops.teams.join(", "));
  if (!facts.listsReleases || hubOff === false) return refusal("backend_remove_update_first");
  if (stops.agents.length > 0) return refusal("backend_remove_agents_running");
  return null;
}

/** The profiles on this computer that reach the same account: they go with
 * the backend, each with its pinned keys, its link to a Host and its
 * consents. A server registered as two Hosts has two. */
function profilesHere(profile, environment) {
  return loadBackendProfiles({ environment })
    .profiles.filter(({ transport }) => reachesSshDestination(transport, profile.transport))
    .map(({ id }) => id);
}

/** A read only. Keep the pinned backend and exact observations out of the
 * public plan: they are for an immediate --stop-agents on this connection. */
async function readPlan(host, environment, registry) {
  const profileId = host.profile.id;
  const found = await readFacts(host);
  const [listed, { backend, targets, ...answered }] = await Promise.all([withReleases(found, host), askBackend(host, registry)]);
  // A removal that was cut off had told this backend to stop. That it did is
  // proved there, by its lock, before anything else goes.
  const removal = backend === "silent" && found.removal?.generation === host.profile.expected.generation ? found.removal : null;
  const stopped = removal?.stopped === true;
  const continues = stopped ? whatIsLeft(found) : null;
  const facts = {
    ...(continues === null || found.current === "works" ? listed : unlistedReleases(listed, found, continues)),
    waits: removal !== null && !stopped,
  };
  const asked = stopped ? { ...answered, stops: NOTHING_STOPS } : answered;
  const { stops, worktrees } = asked;
  const refused = refusalOf(facts, backend, asked, continues);
  const canStopAgents = STOP_CAPABILITIES.every((name) => targets?.backend.profile.expected.capabilities.includes(name));
  const message = canStopAgents && refused?.code === "backend_remove_agents_running"
    ? "These agents are running there. Removing the backend needs them stopped. They stay readable." +
      (stops.agents.some((agent) => agent.overSsh) ? " Agents that Dure runs there over SSH count too." : "")
    : refused && sentence(refused.code, refused.detail, profileId);
  const plan = {
    canStopAgents,
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind: "dure.backend.remove.plan",
    profileId,
    destination: host.destination,
    generation: host.profile.expected.generation,
    backend,
    refusal: refused && { code: refused.code, message },
    /** How much a removal that was cut off had left to do: "rest" where its
     * backend has stopped, "files" where only deleting is left, or null. */
    continues,
    /** Where the Dure app keeps its data in that account, if it is there. */
    app: facts.app && { dataFolder: facts.app.replace(/^~/, facts.home) },
    /** The folders on the way to Dure's files that are links. */
    linked: facts.linked,
    stops,
    removes: {
      releases: facts.releases,
      /** False where the release there is from before it could tell whether
       * something still uses one, or its files changed. */
      releasesChecked: facts.listsReleases,
      /** What an earlier cleanup of releases left there. */
      leftovers: facts.leftovers,
      chatRuntime: facts.chatRuntime,
      commands: facts.commands,
      service: facts.service,
      providerSettings: facts.settings,
      providerFolders: facts.folders,
      cache: facts.cache,
    },
    keeps: {
      /** Null when Dure couldn't look through them. */
      worktrees,
      data: facts.data && { path: `${facts.home}/.dure`, bytes: facts.data.bytes },
      otherCommands: facts.otherCommands,
      /** With what keeps each: the uses that go on, or files that changed. */
      releases: facts.keptReleases,
      unknownReleases: facts.unknownReleases,
      serviceDropIn: facts.serviceDropIn,
      skills: facts.skills,
      settingsCopies: facts.settingsCopies,
      lingering: facts.lingering,
    },
    unread: facts.unread,
    here: { profiles: profilesHere(host.profile, environment) },
  };
  return { plan, targets };
}

/** A binding alone can be old. Match the current selection to the exact
 * terminal generation or Chat conversation before asking to end an Agent. */
async function currentOwner(backend, session) {
  try {
    const id = await sessionOwner(backend, session, REQUEST_DEADLINE_MS);
    if (!isDureDomainIdV1(id)) return null;
    const { observation } = await inspectAgentRuntime({ backend, requestBackend: backend.request }, id);
    if (observation?.receipt?.agentId !== id) return null;
    if (session.chatRuntime) {
      const chat = agentRuntimeChatBinding(observation);
      return chat?.interactionSessionId === session.chatRuntime.interactionSessionId ? id : null;
    }
    const terminal = agentRuntimeTerminalSession(observation);
    return terminal?.sessionId === session.sessionId && terminal.workspaceId === session.workspaceId &&
      sameGeneration(session.runtime.generation, observation.receipt.authority.authority) ? id : null;
  } catch {
    return null;
  }
}

/** Only a complete stop receipt counts. All other sessions are checked
 * again by the next plan, including any that appeared during the attempt. */
async function prepareRemoval({ backend, running, enabled }, agents, selected, environment, onStep) {
  onStep("schedules");
  const paused = await pauseSchedules(backend, enabled);
  const result = { ...paused, stopTotal: selected.size, stoppedAgents: [] };
  if (paused.stopError) return result;
  if ((await activeSchedules(backend))?.length !== 0) {
    return { ...result, stopError: "Dure couldn't confirm that all schedules are paused. Try again." };
  }

  onStep("agents");
  // A session ID alone cannot select between two workspaces.
  const unique = new Map();
  for (const session of running) {
    const id = session.sessionId;
    unique.set(id, unique.has(id) ? null : session);
  }
  for (const agent of agents) {
    const { sessionId, stateKnown, overSsh } = agent;
    const session = unique.get(sessionId);
    if (!session || !selected.has(sessionId) || !stateKnown || overSsh) continue;
    const owner = await currentOwner(backend, session);
    if (!owner) continue;
    const error = await stopAndKeepAgent({ backend, requestBackend: backend.request, environment }, owner);
    if (!error) result.stoppedAgents.push(agent);
  }
  return result;
}

/** Read a plan, or prepare one by stopping only the requested sessions.
 * true means the CLI's own list. An empty selection never means all. */
export function planBackendRemoval({ profileId, stopAgents = false },
  { environment = process.env, loadRegistry, onStep = () => {}, ...given } = {}) {
  return withPinnedProfileHost({ profileId }, { environment, ...given }, async (host) => {
    const registry = loadRegistry?.();
    const { plan, targets } = await readPlan(host, environment, registry);
    if (!stopAgents || !plan.canStopAgents ||
        (plan.refusal && plan.refusal.code !== "backend_remove_agents_running")) return plan;
    const agents = plan.stops.agents;
    const selected = new Set(stopAgents === true ? agents.map((agent) => agent.sessionId) : stopAgents);
    const result = await prepareRemoval(targets, agents, selected, environment, onStep);
    const { plan: after } = await readPlan(host, environment, registry);
    if (result.stopError) {
      after.refusal ??= { code: "backend_remove_refused", message: result.stopError };
    } else {
      const left = new Set();
      for (const agent of after.stops.agents ?? []) {
        left.add(agent.sessionId);
        if (selected.has(agent.sessionId)) agent.cannotStop = true;
      }
      result.stoppedAgents = result.stoppedAgents.filter((agent) => !left.has(agent.sessionId));
    }
    return { ...after, ...result };
  });
}

export function backendRemoveErrorReport(error) {
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind: "dure.backend.remove.error",
    error:
      error instanceof BackendRemoveError
        ? {
            code: error.code,
            message: error.message,
            ...(error.step ? { step: error.step } : {}),
            ...(error.reason ? { reason: error.reason } : {}),
            ...(error.lost?.length > 0 ? { lost: error.lost } : {}),
          }
        : backendProfileAddErrorReport(error).error,
  };
}

const megabytes = (bytes) => (bytes === null ? "size unknown" : `${Math.ceil(bytes / (1024 * 1024))} MB`);

const counted = (list, one, many, label = (item) => item) =>
  `${list.length} ${list.length === 1 ? one : many}: ${list.map(label).join(", ")}`;

/** An agent by what dure stop takes, its name or else its session, and where
 * it works. */
const agentLabel = ({ sessionId, name, provider, cwd, stateKnown }) =>
  [name ? `${name} (${provider})` : `${provider} session ${sessionId}`, ...(cwd ? [`in ${cwd}`] : []),
    ...(stateKnown ? [] : ["(may have ended)"])].join(" ");

const GOES_ON = Object.freeze({
  untold: "whether something there uses it can't be told now",
  command: "your own link leads to it",
  own_settings: "your own entries in Claude's or Codex's settings name it",
  project_settings: "a project's settings name it",
});

/** What goes on using a release without the backend, for a person. */
export const releaseUseText = ({ use, by }) =>
  use === "session"
    ? "a terminal there runs on it"
    : use === "process"
      ? `${by.length === 1 ? "a program there runs" : `${by.length} programs there run`} from it`
      : `${GOES_ON[use] ?? "something there uses it"}${by.length > 0 ? ` (${by.join(", ")})` : ""}`;

function stopLines({ agents, schedules, phones }) {
  return [
    ...(agents === null
      ? ["agents: unknown"]
      : agents.length > 0
        ? [counted(agents, "agent", "agents", agentLabel)]
        : []),
    ...(schedules === null
      ? ["schedules: unknown"]
      : schedules.length > 0
        ? [counted(schedules, "schedule", "schedules")]
        : []),
    ...(phones === null
      ? ["paired phones: unknown"]
      : phones.length > 0
        ? [counted(phones, "paired phone", "paired phones")]
        : []),
    "agents working there while this computer is off, and messages from them",
  ];
}

/** The lines about uncommitted work, first among what stays: it is the
 * person's to look after. */
function worktreeLines({ worktrees, data }) {
  if (worktrees === null) return ["uncommitted work in your worktrees, if there is any: this couldn't look for it"];
  const home = data?.path.replace(/\/[^/]+$/, "");
  const named = (folders) => {
    const listed = folders.slice(0, MAX_LISTED_WORKTREES).map((folder) =>
      home && folder.startsWith(`${home}/`) ? `~${folder.slice(home.length)}` : folder);
    const more = folders.length - listed.length;
    return listed.join(", ") + (more > 0 ? ` and ${more} more, which --json lists` : "");
  };
  return [
    ...(worktrees.uncommitted.length > 0 ? [`uncommitted work in ${named(worktrees.uncommitted)}`] : []),
    ...(worktrees.unread.length > 0
      ? [`worktrees that couldn't be checked for uncommitted work: ${named(worktrees.unread)}`]
      : []),
  ];
}

/** The plan in words: what stops, goes and stays. */
export function formatBackendRemovalPlan({ profileId, destination, refusal, continues, stops, removes, keeps, here, token,
  canStopAgents, pausedSchedules, stoppedAgents, stopError, stopTotal }) {
  const section = (title, lines) => (lines.length === 0 ? [] : [title, ...lines.map((line) => `  ${line}`)]);
  // Then nothing stops there, this removes nothing, and no command of Dure's
  // is left to run: what is still there is the person's to delete.
  const gone = refusal?.code === "backend_remove_nothing_there";
  const unused = gone ? ", once nothing there uses it, which can't be told now" : "";
  return [
    `Removing the Dure backend from ${destination} (backend profile ${profileId})`,
    ...(stoppedAgents ? [
      "Nothing was removed.",
      ...pausedSchedules.map((id) => `Paused schedule ${id}.`),
      ...stoppedAgents.map((agent) => `Stopped and kept ${agentLabel(agent)}.`),
      ...(stopError ? [stopError] : []),
      ...(stoppedAgents.length && stoppedAgents.length < stopTotal ? [`${stoppedAgents.length} of ${stopTotal} agents are stopped.`] : []),
      ...(stops.agents?.some((agent) => agent.cannotStop) ? ["Dure can't stop these from here. Stop them on that server, then try again."] : []),
    ] : ["This only shows the plan: nothing was changed."]),
    ...(continues ? ["An earlier removal stopped halfway. This is what it left."] : []),
    ...(refusal ? ["", `${gone ? "Nothing to stop or remove" : "It can't be removed now"}: ${refusal.message.replace(/\.$/, "")}.`] : []),
    "",
    ...(canStopAgents && refusal?.code === "backend_remove_agents_running"
      ? [`To pause its schedules and stop the agents: dure backend remove ${profileId} --stop-agents`] : []),
    ...section("What stops:", gone ? [] : stopLines(stops)),
    ...section(gone ? "Left there of Dure, for you to delete:" : "Removed from the server:", [
      ...removes.releases.map(({ name, bytes }) => `Dure ${name} (${megabytes(bytes)})${unused}`),
      ...removes.leftovers.map(({ name, bytes }) => `what an earlier cleanup left of Dure ${name} (${megabytes(bytes)})${unused}`),
      ...(gone || removes.releasesChecked || removes.releases.length === 0
        ? []
        : ["  if nothing else there uses them: the Dure release there is too old to tell. " +
            `dure backend update ${profileId} brings one that can`]),
      ...(removes.releases.some(({ processes = 0 }) => processes > 0)
        ? ["  a release that a program there still runs from by then stays, and is named"]
        : []),
      ...(removes.chatRuntime
        ? [`the Claude chat runtime (${megabytes(removes.chatRuntime.bytes)}); the next Claude chat there downloads it again`]
        : []),
      ...(removes.commands.length > 0 ? [`the ${removes.commands.length === 1 ? "command" : "commands"} ${removes.commands.join(", ")}`] : []),
      ...(removes.service ? ["the dure-backend service, which starts it when the server starts"] : []),
      ...(removes.providerSettings.length > 0
        ? [`Dure's own entries in ${removes.providerSettings.join(", ")}`]
        : []),
      ...(removes.providerFolders.length > 0
        ? [`Dure's own folders ${removes.providerFolders.join(", ")}`]
        : []),
      ...(removes.cache ? ["Dure's own files in ~/.cache"] : []),
    ]),
    ...section("Stays on the server:", [
      ...worktreeLines(keeps),
      ...(keeps.data
        ? [
            `${keeps.data.path} (${megabytes(keeps.data.bytes)}): sign-ins and history, with Slack and phone ` +
              "credentials and the key phones trust this server by. Delete it yourself before you give the server " +
              "to someone else",
          ]
        : []),
      "your projects, worktrees and branches, and everything the agents wrote",
      "Hmux, and the terminals the app runs there through it over SSH, without the backend",
      ...(keeps.otherCommands.length > 0
        ? [`commands that aren't this install's: ${keeps.otherCommands.join(", ")}`]
        : []),
      ...keeps.releases.map(
        ({ name, bytes, uses, changed }) =>
          `Dure ${name} (${megabytes(bytes)}): ${[...uses.map(releaseUseText), ...(changed ? ["its files changed since Dure installed it"] : [])].join(", and ")}`,
      ),
      ...(keeps.unknownReleases.length > 0
        ? [`folders among the releases that Dure doesn't know: ${keeps.unknownReleases.join(", ")}`]
        : []),
      ...(keeps.serviceDropIn ? ["your own changes to the dure-backend service"] : []),
      ...(keeps.lingering
        ? ["lingering, which keeps your programs there running after you sign out; loginctl disable-linger turns it off"]
        : []),
      ...(keeps.skills
        ? [gone
            ? "skills put there with dure skills install, in the agents' skills folders. Delete the folders there whose names start with dure yourself"
            : "skills put there with dure skills install; dure skills remove takes each out, while the command is there"]
        : []),
      ...(keeps.settingsCopies.length > 0
        ? [`your settings as they were before Dure changed them: ${keeps.settingsCopies.join(", ")}`]
        : []),
      "Dure's entries in a project's own settings, which this can't look for: where you ran dure integration " +
        `install without --global, ${gone ? "take them out yourself" : "run dure integration uninstall first"}`,
    ]),
    ...section("Removed from this computer:", gone ? [] : [
      `backend ${here.profiles.length === 1 ? "profile" : "profiles"} ${here.profiles.join(", ")}, with the ` +
        "host keys pinned for it; the SSH Host stays",
    ]),
    ...(token ? ["", `To remove it, within ten minutes: dure backend remove ${profileId} --plan ${token}`] : []),
  ].join("\n");
}
