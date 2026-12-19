// `dure backend remove <ID>`: what removing the backend profile <ID> reaches
// would stop, remove and leave (#2245). This release only shows the plan; it
// changes nothing on the server or here, and has no option that does.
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
import { worktreesWithWork } from "./backend-remove-worktrees.mjs";
import { loadBackendProfiles, reachesSshDestination } from "./backend-profiles.mjs";
import { describeSshFailure } from "./backend-ssh-dial.mjs";
import { SSH_STDIN_SHELL } from "./backend-transport.mjs";
import { collectScheduleCommand } from "./schedule-client.mjs";
import { collectFilteredSessionQuery } from "./session-census.mjs";

const API_VERSION = "dure.backend-remove/v1";
// `du` over a large ~/.dure takes a while on a slow disk.
const FACTS_DEADLINE_MS = 120_000;
const MAX_FACTS_BYTES = 64 * 1024;
// It reads every byte of every release there, and what runs on the server.
const RELEASES_DEADLINE_MS = 120_000;
const MAX_RELEASES_BYTES = 4 * 1024 * 1024;
// As long as the session and schedule listings allow a request to take.
const REQUEST_DEADLINE_MS = 10_000;
const PHONE_HUB_CAPABILITY = "phone_hub.v1";
/** A hub that can be turned off, which tells its phones (#2247). */
const HUB_OFF_FEATURE = "host_off.v1";
const SESSION_AGENT_CAPABILITY = "agent_runtime.native_session.resolve.v1";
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
  backend_remove_nothing_there: "there is no Dure backend on that server any more",
  backend_remove_not_installed:
    "a backend answers there, but dure backend install didn't put it there, so this can't tell what belongs to it",
  backend_remove_app_installed:
    "the Dure app is or was used in that account, and the app would start its backend again. Remove the app there " +
    "first, and its folder if that is still there",
  backend_remove_other_backend:
    "the backend there isn't the one this profile pinned, or has changed since. Pin it again with dure backend " +
    "repin, then look again",
  backend_remove_backend_silent:
    "its backend doesn't answer, so the agents it runs can't be listed",
  backend_remove_unknown: "some of what is there couldn't be read, so it can't be told what would stop or go",
  backend_remove_team_hosted: "that backend hosts a team, whose members would lose it",
  backend_remove_update_first:
    "the Dure release there is too old to be removed safely. Update it with dure backend update, then look again",
  backend_remove_agents_running: "agents are running there, or may be. Stop them first",
});

class BackendRemoveError extends Error {
  constructor(code, { detail, ...options } = {}) {
    super(sentence(code, detail), options);
    this.code = code;
    this.name = "BackendRemoveError";
  }
}

const sentence = (code, detail) => (detail ? `${MESSAGES[code]} (${detail})` : MESSAGES[code]);

const refusal = (code, detail) => ({ code, message: sentence(code, detail) });

async function readFacts(host) {
  const exchange = await host.run(SSH_STDIN_SHELL, Buffer.from(HOST_REMOVE_FACTS_SCRIPT, "utf8"), {
    deadlineMs: FACTS_DEADLINE_MS,
    maxResponseBytes: MAX_FACTS_BYTES,
  });
  if (exchange?.kind !== "success") {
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
  if (facts.system !== "Linux" || facts.releases.length === 0) return { ...facts, ...none };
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

/** Every session there, terminal and Chat, whichever computer started it, over
 * every page of the listing; null when one could be missing from it. */
async function sessionsThere({ profile, request: requestBackend }) {
  const report = await collectFilteredSessionQuery(
    {
      backend: { profile },
      requestBackend,
      deadlineMs: REQUEST_DEADLINE_MS,
    },
    () => true,
  );
  return report.kind === "dure.sessions.list" && report.aliveComplete === true ? report.sessions : null;
}

/** The agents among `sessions` that run. One whose state can't be told counts
 * as running. */
const runningAmong = (sessions) =>
  sessions.filter(({ liveness, provider }) => liveness.state !== "exited" && provider.id !== "local-shell");

/** The name its Run gave the agent of `session`, or null where it has none or
 * it can't be read: an agent the app started has no Run there. */
async function agentName({ profile, request }, session, deadlineMs) {
  const ask = async (operation, body) =>
    (await request(profile, { operation, body: { schemaVersion: 1, ...body }, requiredCapabilities: [operation] }, { deadlineMs }))
      .result;
  try {
    const { sessionId, workspaceId } = session;
    const bound = await ask(SESSION_AGENT_CAPABILITY, { sessionId, workspaceId });
    const agents = bound?.complete === true && bound.sessionId === sessionId ? bound.agents : [];
    // Two agents bound to one session: nobody can say whose it is.
    if (agents?.length !== 1) return null;
    const { agentId } = agents[0];
    const listed = await ask(RUNS_CAPABILITY, { selector: agentId });
    const run = listed?.runs?.find((entry) => entry?.agentId === agentId);
    return run?.agentNameSupplied === true && typeof run.name === "string" ? shown(run.name) : null;
  } catch {
    return null;
  }
}

/** The agents' names, by session, as far as the time for them goes. */
async function agentNames(backend, sessions) {
  const names = new Map();
  const { capabilities } = backend.profile.expected;
  if (![SESSION_AGENT_CAPABILITY, RUNS_CAPABILITY].every((name) => capabilities.includes(name))) return names;
  const end = Date.now() + NAMES_DEADLINE_MS;
  const waiting = sessions.slice(0, MAX_NAMED_AGENTS);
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

const asAgent = (session, name) => ({
  sessionId: shown(session.sessionId),
  name: name ?? null,
  provider: shown(session.provider.id),
  cwd: session.cwd ? shown(session.cwd) : null,
  stateKnown: session.liveness.state === "alive",
});

/** The schedules that would no longer run; null when they can't be read. */
async function activeSchedules({ profile, request: requestBackend }) {
  const report = await collectScheduleCommand({
    action: "list",
    backend: { profile },
    requestBackend,
    deadlineMs: REQUEST_DEADLINE_MS,
  });
  if (!Array.isArray(report.schedules) || report.complete !== true) return null;
  return report.schedules.filter(({ enabled }) => enabled).map(({ scheduleId }) => shown(scheduleId));
}

/** `key`'s list from the phone hub's `operation`, as `pick` reads each entry:
 * empty where the backend has no hub, or one that was never set up, and null
 * when it can't be read. */
async function hubList({ profile, request }, operation, key, pick) {
  if (!profile.expected.capabilities.includes(PHONE_HUB_CAPABILITY)) return [];
  try {
    const { result } = await request(
      profile,
      { operation, body: { schemaVersion: 1 }, requiredCapabilities: [PHONE_HUB_CAPABILITY] },
      { deadlineMs: REQUEST_DEADLINE_MS },
    );
    const listed = result?.[key];
    return Array.isArray(listed) ? listed.map(pick) : null;
  } catch (error) {
    return codeOf(error) === "phone_hub_identity_absent" ? [] : null;
  }
}

/** A name from the server as a terminal may print it: on one line, without
 * control characters. */
const shown = (value) => hostText(value) || "unnamed";

/** Whether the hub there can be turned off and tell its phones: true where
 * there is none, or one that was never set up, and null when it can't be told. */
async function hubTurnsOff({ profile, request }) {
  if (!profile.expected.capabilities.includes(PHONE_HUB_CAPABILITY)) return true;
  try {
    const { result } = await request(
      profile,
      { operation: "phone_hub.status", body: { schemaVersion: 1 }, requiredCapabilities: [PHONE_HUB_CAPABILITY] },
      { deadlineMs: REQUEST_DEADLINE_MS },
    );
    return Array.isArray(result?.features) && result.features.includes(HUB_OFF_FEATURE);
  } catch (error) {
    return codeOf(error) === "phone_hub_identity_absent" ? true : null;
  }
}

/** Whether the pinned backend answers, and what it says is there. */
async function askBackend(host) {
  const { state, profile } = await askedBackend(host);
  if (state !== "answers") return { backend: state, ...UNASKED };
  const backend = { profile, request: host.request };
  const [sessions, schedules, phones, teams, hubOff] = await Promise.all([
    sessionsThere(backend),
    activeSchedules(backend),
    hubList(backend, "phone_hub.devices", "devices", (device) => shown(device?.label)),
    hubList(backend, "phone_hub.team_list", "organizations", (team) => shown(team?.name)),
    hubTurnsOff(backend),
  ]);
  const running = sessions && runningAmong(sessions);
  const [names, worktrees] = await Promise.all([
    agentNames(backend, running ?? []),
    // An ended session has no folder any more; its project still has.
    worktreesWithWork(host, backend, (running ?? []).flatMap(({ cwd }) => cwd ?? [])),
  ]);
  return {
    backend: state,
    /** What stops with the backend, each list null when it can't be read. */
    stops: {
      agents: running && running.map((session) => asAgent(session, names.get(session.sessionId))),
      schedules,
      phones: hubOff === null ? null : phones,
      teams,
    },
    hubOff,
    worktrees,
  };
}

/** A backend that doesn't answer, or isn't the pinned one, says nothing. */
const UNASKED = Object.freeze({
  stops: { agents: null, schedules: null, phones: null, teams: null },
  hubOff: null,
  worktrees: null,
});

/** Why the backend can't be removed now, the first reason a person has to
 * deal with; null when it could be. */
function refusalOf(facts, backend, { stops, hubOff }) {
  if (facts.system !== "Linux") {
    return refusal("backend_remove_host_unsupported", facts.system ?? "an unknown system");
  }
  if (facts.app) return refusal("backend_remove_app_installed", facts.app);
  if (facts.unread.length > 0) return refusal("backend_remove_unknown", facts.unread.join(", "));
  if (facts.releases.length === 0 && facts.commands.length === 0 && !facts.service) {
    return refusal(backend === "silent" ? "backend_remove_nothing_there" : "backend_remove_not_installed");
  }
  if (backend === "replaced") return refusal("backend_remove_other_backend");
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

/**
 * The plan for removing the backend `profileId` reaches, over that profile's
 * own known_hosts file and credential. It changes nothing. `refusal` says why
 * the backend couldn't be removed as things stand, and is null when it could.
 */
export function planBackendRemoval({ profileId }, { environment = process.env, ...given } = {}) {
  return withPinnedProfileHost({ profileId }, { environment, ...given }, async (host) => {
    const found = await readFacts(host);
    const [facts, { backend, ...asked }] = await Promise.all([withReleases(found, host), askBackend(host)]);
    const { stops, worktrees } = asked;
    return {
      schemaVersion: 1,
      apiVersion: API_VERSION,
      kind: "dure.backend.remove.plan",
      profileId,
      destination: host.destination,
      backend,
      refusal: refusalOf(facts, backend, asked),
      /** Where the Dure app keeps its data in that account, if it is there. */
      app: facts.app && { dataFolder: facts.app.replace(/^~/, facts.home) },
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
  });
}

export function backendRemoveErrorReport(error) {
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind: "dure.backend.remove.error",
    error:
      error instanceof BackendRemoveError
        ? { code: error.code, message: error.message }
        : backendProfileAddErrorReport(error).error,
  };
}

const megabytes = (bytes) => (bytes === null ? "size unknown" : `${Math.ceil(bytes / (1024 * 1024))} MB`);

const counted = (list, one, many, label = (item) => item) =>
  `${list.length} ${list.length === 1 ? one : many}: ${list.map(label).join(", ")}`;

/** An agent as a person knows it: a server's listing has no names, so by what
 * it runs and where, or by its session when the listing has no folder for it. */
const agentLabel = ({ sessionId, name, provider, cwd, stateKnown }) =>
  `${name ? `${name} (${provider})` : provider} ${cwd ? `in ${cwd}` : `session ${sessionId}`}${stateKnown ? "" : " (may have ended)"}`;

const GOES_ON = Object.freeze({
  command: "your own link leads to it",
  own_settings: "your own entries in Claude's or Codex's settings name it",
  project_settings: "a project's settings name it",
});

/** What goes on using a release without the backend, for a person. */
const useText = ({ use, by }) =>
  use === "session"
    ? "a terminal there runs on it"
    : `${GOES_ON[use] ?? "something there uses it"} (${by.join(", ")})`;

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
export function formatBackendRemovalPlan({ profileId, destination, refusal, stops, removes, keeps, here }) {
  const section = (title, lines) => (lines.length === 0 ? [] : [title, ...lines.map((line) => `  ${line}`)]);
  return [
    `Removing the Dure backend from ${destination} (backend profile ${profileId})`,
    "This only shows the plan: nothing was changed, and this release can't carry it out yet.",
    ...(refusal ? ["", `It can't be removed now: ${refusal.message}.`] : []),
    "",
    ...section("What stops:", stopLines(stops)),
    ...section("Removed from the server:", [
      ...removes.releases.map(({ name, bytes }) => `Dure ${name} (${megabytes(bytes)})`),
      ...removes.leftovers.map(({ name, bytes }) => `what an earlier cleanup left of Dure ${name} (${megabytes(bytes)})`),
      ...(removes.releasesChecked
        ? []
        : ["  if nothing else there uses them: the Dure release there is too old to tell. dure backend update brings one that can"]),
      ...(removes.releases.some(({ processes = 0 }) => processes > 0)
        ? ["  a release that a program there still runs from by then stays until a later cleanup"]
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
      "Hmux, which this app still runs sessions there through",
      ...(keeps.otherCommands.length > 0
        ? [`commands that aren't this install's: ${keeps.otherCommands.join(", ")}`]
        : []),
      ...keeps.releases.map(
        ({ name, bytes, uses, changed }) =>
          `Dure ${name} (${megabytes(bytes)}): ${[...uses.map(useText), ...(changed ? ["its files changed since Dure installed it"] : [])].join(", and ")}`,
      ),
      ...(keeps.unknownReleases.length > 0
        ? [`folders among the releases that Dure doesn't know: ${keeps.unknownReleases.join(", ")}`]
        : []),
      ...(keeps.serviceDropIn ? ["your own changes to the dure-backend service"] : []),
      ...(keeps.lingering
        ? ["lingering, which keeps your programs there running after you sign out; loginctl disable-linger turns it off"]
        : []),
      ...(keeps.skills
        ? ["skills put there with dure skills install; dure skills remove takes each out, while the command is there"]
        : []),
      ...(keeps.settingsCopies.length > 0
        ? [`your settings as they were before Dure changed them: ${keeps.settingsCopies.join(", ")}`]
        : []),
      "Dure's entries in a project's own settings, which this can't look for: where you ran dure integration " +
        "install without --global, run dure integration uninstall first",
    ]),
    ...section("Removed from this computer:", [
      `backend ${here.profiles.length === 1 ? "profile" : "profiles"} ${here.profiles.join(", ")}, with the ` +
        "host keys pinned for it; the SSH Host stays",
    ]),
  ].join("\n");
}
