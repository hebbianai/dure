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
import { HOST_REMOVE_FACTS_SCRIPT, parseRemoveFacts } from "./backend-remove-host.mjs";
import { loadBackendProfiles, reachesSshDestination } from "./backend-profiles.mjs";
import { describeSshFailure } from "./backend-ssh-dial.mjs";
import { SSH_STDIN_SHELL } from "./backend-transport.mjs";
import { collectScheduleCommand } from "./schedule-client.mjs";
import { collectFilteredSessionQuery } from "./session-census.mjs";

const API_VERSION = "dure.backend-remove/v1";
// `du` over a large ~/.dure takes a while on a slow disk.
const FACTS_DEADLINE_MS = 120_000;
const MAX_FACTS_BYTES = 64 * 1024;
// As long as the session and schedule listings allow a request to take.
const REQUEST_DEADLINE_MS = 10_000;
const PHONE_HUB_CAPABILITY = "phone_hub.v1";

const MESSAGES = Object.freeze({
  backend_remove_ssh_failed:
    "that server can't be reached, so nothing there can be removed. Its backend and agents keep running",
  backend_remove_host_unreadable: "what Dure has on that server couldn't be read whole. Try again",
  backend_remove_host_unsupported: "only a Linux server's backend can be removed this way",
  backend_remove_nothing_there: "there is no Dure backend on that server any more",
  backend_remove_app_installed:
    "the Dure app is used in that account and owns its backend: it would start it again. Remove the app there first",
  backend_remove_other_backend:
    "another backend runs there than the one this profile pins. Pin it again with dure backend repin, then look again",
  backend_remove_backend_silent:
    "its backend doesn't answer, so the agents it runs can't be listed",
  backend_remove_unknown: "it can't be told what would stop there",
  backend_remove_team_hosted: "that backend hosts a team, whose members would lose it",
  backend_remove_agents_running: "agents are running there. Stop them first",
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
    throw new BackendRemoveError("backend_remove_ssh_failed", { detail: describeSshFailure(exchange) });
  }
  const facts = parseRemoveFacts(exchange.stdout);
  if (facts === null) throw new BackendRemoveError("backend_remove_host_unreadable");
  return facts;
}

/** The code the backend refused with, or the transport's own. */
const codeOf = (error) => error?.details?.code ?? error?.code;

/** Whether the backend this profile pins answers now. */
async function backendState(host) {
  try {
    await host.request(host.profile, { operation: "backend.ping", body: { schemaVersion: 1 } }, {
      deadlineMs: REQUEST_DEADLINE_MS,
    });
    return "answers";
  } catch (error) {
    return codeOf(error) === "backend_transport_generation_mismatch" ? "replaced" : "silent";
  }
}

/** The agents running there, terminal and Chat, whichever computer started
 * them, over every page of the listing; null when one could be missing from
 * it. One whose state can't be told counts as running. */
async function runningAgents(host) {
  const report = await collectFilteredSessionQuery(
    {
      backend: { profile: host.profile },
      requestBackend: (_profile, request, options) => host.request(host.profile, request, options),
      deadlineMs: REQUEST_DEADLINE_MS,
    },
    ({ liveness }) => liveness.state !== "exited",
  );
  if (report.kind !== "dure.sessions.list" || report.aliveComplete !== true) return null;
  return report.sessions
    .filter(({ provider }) => provider.id !== "local-shell")
    .map((session) => ({
      sessionId: session.sessionId,
      provider: session.provider.id,
      name: session.clientProjection?.agents?.[0]?.name ?? null,
      cwd: session.cwd ?? null,
    }));
}

/** The schedules that would no longer run; null when they can't be read. */
async function activeSchedules(host) {
  const report = await collectScheduleCommand({
    action: "list",
    backend: { profile: host.profile },
    requestBackend: (_profile, request, options) => host.request(host.profile, request, options),
    deadlineMs: REQUEST_DEADLINE_MS,
  });
  if (!Array.isArray(report.schedules) || report.complete !== true) return null;
  return report.schedules.filter(({ enabled }) => enabled).map(({ scheduleId }) => scheduleId);
}

/** `key`'s list from the phone hub's `operation`, as `pick` reads each entry:
 * empty where the backend has no hub, or one that was never set up, and null
 * when it can't be read. */
async function hubList(host, operation, key, pick) {
  if (!host.profile.expected.capabilities.includes(PHONE_HUB_CAPABILITY)) return [];
  try {
    const { result } = await host.request(
      host.profile,
      { operation, body: { schemaVersion: 1 }, requiredCapabilities: [PHONE_HUB_CAPABILITY] },
      { deadlineMs: REQUEST_DEADLINE_MS },
    );
    const listed = result?.[key];
    return Array.isArray(listed) ? listed.map(pick) : null;
  } catch (error) {
    return codeOf(error) === "phone_hub_identity_absent" ? [] : null;
  }
}

const named = (value) => (typeof value === "string" && value ? value : "unnamed");

/** What stops with the backend, each list null when it can't be read. */
async function whatStops(host) {
  const [agents, schedules, phones, teams] = await Promise.all([
    runningAgents(host),
    activeSchedules(host),
    hubList(host, "phone_hub.devices", "devices", ({ label }) => named(label)),
    hubList(host, "phone_hub.team_list", "organizations", ({ name }) => named(name)),
  ]);
  return { agents, schedules, phones, teams };
}

/** Why the backend can't be removed now, the first reason a person has to
 * deal with; null when it could be. */
function refusalOf(facts, backend, stops) {
  if (facts.system !== "Linux") {
    return refusal("backend_remove_host_unsupported", facts.system ?? "an unknown system");
  }
  if (facts.app) return refusal("backend_remove_app_installed");
  if (facts.releases.length === 0 && facts.commands.length === 0 && !facts.service) {
    return refusal("backend_remove_nothing_there");
  }
  if (backend === "replaced") return refusal("backend_remove_other_backend");
  if (backend === "silent") return refusal("backend_remove_backend_silent");
  const unread = Object.keys(stops).filter((kind) => stops[kind] === null);
  if (unread.length > 0) return refusal("backend_remove_unknown", `unread: ${unread.join(", ")}`);
  if (stops.teams.length > 0) return refusal("backend_remove_team_hosted", stops.teams.join(", "));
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
    const facts = await readFacts(host);
    const backend = await backendState(host);
    const stops =
      backend === "answers"
        ? await whatStops(host)
        : { agents: null, schedules: null, phones: null, teams: null };
    return {
      schemaVersion: 1,
      apiVersion: API_VERSION,
      kind: "dure.backend.remove.plan",
      profileId,
      destination: host.destination,
      backend,
      refusal: refusalOf(facts, backend, stops),
      stops,
      removes: {
        releases: facts.releases,
        chatRuntime: facts.chatRuntime,
        commands: facts.commands,
        service: facts.service,
        providerSettings: facts.settings,
      },
      keeps: {
        data: facts.data && { path: `${facts.home}/.dure`, bytes: facts.data.bytes },
        otherCommands: facts.otherCommands,
        unknownReleases: facts.unknownReleases,
        serviceDropIn: facts.serviceDropIn,
      },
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
 * it runs and where. */
const agentLabel = ({ name, provider, cwd }) => name ?? `${provider} in ${cwd ?? "an unknown folder"}`;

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
      ...(removes.chatRuntime
        ? [`the Claude chat runtime (${megabytes(removes.chatRuntime.bytes)}); a later install downloads it again`]
        : []),
      ...(removes.commands.length > 0 ? [`the commands ${removes.commands.join(", ")}`] : []),
      ...(removes.service ? ["the dure-backend service, which starts it when the server starts"] : []),
      ...(removes.providerSettings.length > 0
        ? [`Dure's own entries in ${removes.providerSettings.join(", ")}`]
        : []),
    ]),
    ...section("Stays on the server:", [
      ...(keeps.data
        ? [
            `${keeps.data.path} (${megabytes(keeps.data.bytes)}): sign-ins and history, with Slack and phone ` +
              "credentials. Delete it yourself before you give the server to someone else",
          ]
        : []),
      "your projects, worktrees and branches, and everything the agents wrote",
      "Hmux, which this app still runs sessions there through",
      ...(keeps.otherCommands.length > 0
        ? [`commands that aren't this install's: ${keeps.otherCommands.join(", ")}`]
        : []),
      ...(keeps.unknownReleases.length > 0
        ? [`folders among the releases that Dure doesn't know: ${keeps.unknownReleases.join(", ")}`]
        : []),
      ...(keeps.serviceDropIn ? ["your own changes to the dure-backend service"] : []),
    ]),
    ...section("Removed from this computer:", [
      `backend ${here.profiles.length === 1 ? "profile" : "profiles"} ${here.profiles.join(", ")}, with the ` +
        "host keys pinned for it; the SSH Host stays",
    ]),
  ].join("\n");
}
