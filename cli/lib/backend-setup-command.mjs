import {
  addSshBackendProfile,
  backendProfileAddErrorReport,
  formatBackendProfileAddReport,
  formatBackendProfileRepinReport,
  lookupAppSshHost,
  parseBackendProfileAddArguments,
  pinAppSshHostKeys,
  repinSshBackendProfile,
} from "./backend-profile-add.mjs";
import { removeSshProfile } from "./backend-profile-files.mjs";
import { BACKEND_COMMANDS } from "./backend-commands-help.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { missingOptionValue } from "./option-value.mjs";
import { commandUsage, formatSubcommandHelp } from "./command-help.mjs";
import { BackendProfileError, loadBackendProfiles } from "./backend-profiles.mjs";
import { loadBackendProfilesWithDefault } from "./local-backend.mjs";
import { PROFILES_COMMANDS } from "./profiles-commands-help.mjs";
import { resolveAppSshHostId } from "./ssh-host-selection.mjs";

// Commands that set up a backend. `profiles add` pins the backend already
// running on a registered app SSH host; `backend install` installs this CLI's
// release there first, and `backend check` says whether it would, changing
// nothing. They read the host from the connected app and report the same
// way. `backend update` installs this CLI's release on the host a
// profile reaches, through that profile alone; `backend repin` pins that
// profile to the backend now running there, after it was replaced from
// another computer. `backend prepare` and `backend releases` run on the
// backend's own host.
// `profiles remove` takes a profile out again, with the host keys it pinned.

export { runBackendEndPreviousCommand, runBackendPreviousCommand } from "./backend-previous.mjs";
export { runBackendLeaveHereCommand } from "./backend-leave-here.mjs";
export { runBackendRemoveHereCommand } from "./backend-remove-here.mjs";

const backendUsage = (name) => commandUsage(BACKEND_COMMANDS, name);

/** `bytes` in megabytes, as a download's size and rate are said: 101.7 MB. */
const megabytes = (bytes) => (bytes / 1e6).toFixed(1);

/** How long `ms` took: 1.5 s under ten seconds, then 48 s, then 1 min 52 s. */
function took(ms) {
  if (ms < 10_000) return `${(ms / 1_000).toFixed(1)} s`;
  const seconds = Math.round(ms / 1_000);
  return seconds < 60 ? `${seconds} s` : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
}

/** What the download took, said before the install begins (#3099). */
function downloaded({ bytes, downloadMs }) {
  if (!Number.isSafeInteger(bytes) || !Number.isSafeInteger(downloadMs)) return "";
  const rate = downloadMs > 0 ? ` (${megabytes(bytes / (downloadMs / 1_000))} MB/s)` : "";
  return `Downloaded ${megabytes(bytes)} MB in ${took(downloadMs)}${rate}. `;
}

const PROGRESS = Object.freeze({
  download: ({ name, bytes, onHost, hostSaid }) => {
    const named = `${name}${Number.isSafeInteger(bytes) ? ` (${megabytes(bytes)} MB)` : ""}`;
    if (onHost) return `Downloading ${named} on the host…`;
    return hostSaid === undefined
      ? `Downloading and verifying ${named}…`
      : `The host can't download it itself (${hostSaid}). Downloading and verifying ${named} here…`;
  },
  install: (event) => `${downloaded(event)}Installing it on the host and starting its backend…`,
  connect: () => "Connecting to the new backend…",
  check: () =>
    "Setting its start at boot, removing releases nothing uses there and checking what else it needs…",
});

/** The same for the steps of `dure backend remove`. */
const REMOVE_PROGRESS = Object.freeze({
  schedules: "Pausing its schedules…",
  agents: "Stopping agents…",
  settings: "Taking Dure's entries out of Claude's and Codex's settings there…",
  service: "Taking away its start with the server…",
  phones: "Telling its phones…",
  backend: "Stopping the backend…",
  files: "Deleting Dure's files there…",
});

/** Run `perform` and print its report, or its error report and exit 2. */
async function reportOutcome(opts, perform, { format, errorReport }) {
  try {
    const report = await perform();
    process.stdout.write(`${opts.json ? JSON.stringify(report) : format(report)}\n`);
    // A check that found a refusal ran, and says no.
    if (report.refusal) process.exitCode = 1;
  } catch (error) {
    const report = errorReport(error);
    if (opts.json) {
      process.stdout.write(`${JSON.stringify(report)}\n`);
    } else {
      process.stderr.write(`\x1b[31m${report.error.code}: ${report.error.message}\x1b[0m\n`);
    }
    process.exitCode = 2;
  }
}

/** Each stage of a long install on stderr: a sentence, or with `--json` one
 * JSON line per stage, so stdout keeps the single report. A reader that went
 * away (the app that started the update quit) does not stop the install
 * halfway, past its rollback: the failed write is dropped. */
const progressFor = (opts, inJson = backendSetupProgress, inWords = backendSetupProgressText) => {
  process.stderr.on("error", () => {});
  return (event) => {
    process.stderr.write(`${opts.json ? JSON.stringify(inJson(event)) : inWords(event)}\n`);
  };
};

/** The line a stage prints without --json. */
export function backendSetupProgressText(event) {
  return PROGRESS[event.stage](event);
}

/** The JSON line a stage prints: `stage`; the package name and size (`bytes`)
 * while it downloads and once it installs; and then how long the download and
 * its check took (`downloadMs`). A download says whether the host makes it
 * (`onHost`), or why the host could not and it is made here (`hostSaid`). */
export function backendSetupProgress({ stage, name, bytes, onHost, hostSaid, downloadMs }) {
  return {
    schemaVersion: 1,
    kind: "dure.backend.install.progress",
    stage,
    ...(name === undefined ? {} : { name }),
    ...(bytes === undefined ? {} : { bytes }),
    ...(onHost === undefined ? {} : { onHost }),
    ...(hostSaid === undefined ? {} : { hostSaid }),
    ...(downloadMs === undefined ? {} : { downloadMs }),
  };
}

/** `context`: the CLI's `fail`, script path, app descriptor and release version.
 * `help` is the command's own, which a refusal prints. `flags` are the
 * boolean options this command takes besides `--json`. A command that
 * `readsOnly` changes nothing here: it reads the profiles as they are, with
 * none where there is no catalog, and never starts this computer's backend. */
async function runHostCommand(
  opts,
  context,
  help,
  { perform, format, errorReport, flags = [], readsOnly = false },
) {
  const args = opts.rest.slice(1);
  if (args.at(-1) === "--host") context.fail(missingOptionValue("--host"));
  const request = parseBackendProfileAddArguments(args.filter((arg) => !flags.includes(arg)));
  // `--check` is no option of these: `dure backend check` checks.
  if (!request || opts.backendSpecified || opts.check) context.fail(help);
  await reportOutcome(
    opts,
    () => {
      const hostId = resolveAppSshHostId(request.hostId, {
        registry: context.loadRegistry?.(),
      });
      return perform(
        { ...request, hostId },
        {
          ...Object.fromEntries(flags.map((flag) => [optionName(flag), args.includes(flag)])),
          loadCatalog: readsOnly
            ? () => loadBackendProfilesIfAny()
            : () =>
                loadBackendProfilesWithDefault({
                  bootstrapMissing: true,
                  cliScriptPath: context.cliScriptPath,
                }),
          lookupHost: (id) =>
            lookupAppSshHost(id, { descriptor: context.loadServer() }),
          pinHostKeys: (pinRequest) =>
            pinAppSshHostKeys(pinRequest, { descriptor: context.loadServer() }),
          packageVersion: context.packageVersion,
          onProgress: progressFor(opts),
        },
      );
    },
    { format, errorReport },
  );
}

/** This computer's backend profiles as they are, or none where it has no
 * catalog yet. */
function loadBackendProfilesIfAny() {
  try {
    return loadBackendProfiles();
  } catch (error) {
    if (error instanceof BackendProfileError && error.code === "backend_profiles_config_missing") {
      return { profiles: [] };
    }
    throw error;
  }
}

/** `--allow-downgrade` as `allowDowngrade`. */
function optionName(flag) {
  return flag.slice(2).replace(/-([a-z])/g, (_match, letter) => letter.toUpperCase());
}

/** `dure profiles add <ID> --host <HOST>`: pin a backend already running there. */
export function runProfilesAddCommand(opts, context) {
  return runHostCommand(opts, context, formatSubcommandHelp(PROFILES_COMMANDS, "add"), {
    perform: addSshBackendProfile,
    format: formatBackendProfileAddReport,
    errorReport: backendProfileAddErrorReport,
  });
}

/** `dure backend install <ID> --host <HOST>`: install this release there, then pin it. */
export async function runBackendInstallCommand(opts, context) {
  const { backendInstallErrorReport, formatBackendInstallReport, installSshBackend } =
    await import("./backend-install.mjs");
  return runHostCommand(opts, context, formatSubcommandHelp(BACKEND_COMMANDS, "install"), {
    perform: installSshBackend,
    format: formatBackendInstallReport,
    errorReport: backendInstallErrorReport,
    flags: ["--allow-downgrade"],
  });
}

/** `dure backend check <ID> --host <HOST>`: whether `dure backend install`
 * would install this release there, and how much room it needs there; it
 * changes nothing. A command of its own, not an option of install, so that a
 * CLI from before it refuses it instead of installing. */
export async function runBackendCheckCommand(opts, context) {
  const { backendInstallErrorReport, checkSshBackendInstall, formatBackendInstallCheckReport } =
    await import("./backend-install.mjs");
  return runHostCommand(opts, context, formatSubcommandHelp(BACKEND_COMMANDS, "check"), {
    perform: checkSshBackendInstall,
    format: formatBackendInstallCheckReport,
    errorReport: backendInstallErrorReport,
    flags: ["--allow-downgrade"],
    readsOnly: true,
  });
}

/** The one profile ID a command over an existing profile takes, and the
 * boolean `flags` it allows, by their option names. */
function profileIdArguments(opts, context, usage, flags = []) {
  const args = opts.rest.slice(1).filter((arg) => !flags.includes(arg));
  if (args.length !== 1 || args[0].startsWith("-") || opts.backendSpecified || opts.check) {
    context.fail(`Usage: ${usage}`);
  }
  return {
    profileId: args[0],
    ...Object.fromEntries(flags.map((flag) => [optionName(flag), opts.rest.includes(flag)])),
  };
}

/** `dure profiles remove <ID>`: take SSH profile `<ID>` out, with the host
 * keys it pinned. It needs no app and connects to nothing. */
export async function runProfilesRemoveCommand(opts, context) {
  const { profileId } = profileIdArguments(opts, context, commandUsage(PROFILES_COMMANDS, "remove"));
  await reportOutcome(
    opts,
    async () => ({
      schemaVersion: 1,
      apiVersion: "dure.backend-profiles/v1",
      kind: "dure.backend_profiles.remove",
      profileId,
      removed: removeSshProfile(profileId),
    }),
    { format: formatProfileRemoveReport, errorReport: backendProfileAddErrorReport },
  );
}

function formatProfileRemoveReport({ profileId, removed }) {
  return removed.profile
    ? `Removed backend profile ${profileId}${removed.pinnedKeys ? " and the host keys it pinned" : ""}`
    : `Removed what was left of backend profile ${profileId}`;
}

/** `dure backend update <ID>`: install this release on the host profile `<ID>`
 * reaches, then pin it again. */
export async function runBackendUpdateCommand(opts, context) {
  const { profileId } = profileIdArguments(opts, context, backendUsage("update"));
  const { backendInstallErrorReport, formatBackendInstallReport, updateSshBackend } = await import(
    "./backend-install.mjs"
  );
  await reportOutcome(
    opts,
    () =>
      updateSshBackend(
        { profileId },
        { packageVersion: context.packageVersion, onProgress: progressFor(opts) },
      ),
    { format: formatBackendInstallReport, errorReport: backendInstallErrorReport },
  );
}

/** `dure backend repin <ID> [--if-updated]`: pin profile `<ID>` to the
 * backend now running on its host, installing nothing; with --if-updated,
 * only when it is the same instance on the same or a newer release. */
export async function runBackendRepinCommand(opts, context) {
  const request = profileIdArguments(opts, context, backendUsage("repin"), ["--if-updated"]);
  await reportOutcome(opts, () => repinSshBackendProfile(request, {}), {
    format: formatBackendProfileRepinReport,
    errorReport: backendProfileAddErrorReport,
  });
}

const removalProgress = (opts) => progressFor(
  opts,
  (stage) => ({ schemaVersion: 1, kind: "dure.backend.remove.progress", stage }),
  (stage) => REMOVE_PROGRESS[stage],
);

/** `dure backend remove <ID>`: what removing the backend on the host profile
 * `<ID>` reaches would stop, remove and leave, with the token that carries it
 * out. --stop-agents prepares a new plan but never carries it out. */
export async function runBackendRemoveCommand(opts, context) {
  const [command, id, flag, token, ...rest] = opts.rest;
  if (opts.rest.includes("--stop-agents") && opts.rest.includes("--plan")) {
    context.fail("--stop-agents and --plan cannot be used together. Stop the agents first, then confirm the new plan.");
  }
  const stopping = flag === "--stop-agents";
  const sessions = opts.rest.slice(3);
  if (stopping && sessions.some((arg) => !arg.startsWith("--session=") || !isDureDomainIdV1(arg.slice(10)))) {
    context.fail("Use --stop-agents alone or with --session=ID for each session to stop.");
  }
  if (flag === "--plan" && token === undefined) context.fail("--plan needs the token from the removal preview.");
  const carriesOut = flag === "--plan" && token !== undefined && rest.length === 0;
  const { profileId } = profileIdArguments(
    carriesOut || stopping ? { ...opts, rest: [command, id] } : opts, context, backendUsage("remove"),
  );
  const { backendRemoveErrorReport, formatBackendRemovalPlan, planBackendRemoval } = await import(
    "./backend-remove.mjs"
  );
  const { formatBackendRemoved, removalToken, removeBackend } = await import("./backend-remove-run.mjs");
  await reportOutcome(
    opts,
    async () => {
      if (carriesOut) return removeBackend({ profileId, token }, { onStep: removalProgress(opts) });
      const stopAgents = stopping && (sessions.length === 0 || sessions.map((arg) => arg.slice(10)));
      const plan = await planBackendRemoval({ profileId, stopAgents }, {
        loadRegistry: context.loadRegistry, ...(stopping && { onStep: removalProgress(opts) }),
      });
      return { ...plan, token: removalToken(plan) };
    },
    {
      format: (report) => (report.kind === "dure.backend.remove.done" ? formatBackendRemoved : formatBackendRemovalPlan)(report),
      errorReport: backendRemoveErrorReport,
    },
  );
}

/** `dure backend prepare [--if-present]`: download what this host's Claude
 * chats need ahead of the next one; with --if-present, only where an earlier
 * version of it is. */
export async function runBackendPrepareCommand(opts, { cliScriptPath, fail }) {
  const flags = opts.rest.slice(1);
  if (flags.some((flag) => flag !== "--if-present") || flags.length > 1 || opts.backendSpecified) {
    fail(`Usage: ${backendUsage("prepare")}`);
  }
  const { claudeChatRuntimeDependency, prepareClaudeChatRuntime } = await import(
    "./claude-chat-runtime.mjs"
  );
  const dependencies = [
    claudeChatRuntimeDependency(
      await prepareClaudeChatRuntime({ cliScriptPath, onlyIfPresent: flags.length === 1 }),
    ),
  ];
  process.stdout.write(
    opts.json
      ? `${JSON.stringify({ schemaVersion: 1, kind: "dure.backend.prepare", dependencies })}\n`
      : dependencies
          .map((dependency) => `${dependency.ok ? "✓" : "✗"} ${dependency.label} — ${dependency.guidance}\n`)
          .join(""),
  );
  if (!dependencies.every((dependency) => dependency.ok)) process.exitCode = 1;
}

/** `dure backend releases`: the releases installed here, and their cleanup. */
export async function runBackendReleasesCommand(opts, context) {
  const { runBackendReleasesCommand: run } = await import("./backend-releases-command.mjs");
  process.exitCode = run(opts, context);
}

/** `dure backend team-trial`: offer this computer team chat for an internal trial. */
export async function runBackendTeamTrialCommand(opts, context) {
  const { runBackendTeamTrialCommand: run } = await import("./backend-team-trial.mjs");
  process.exitCode = await run(opts, context);
}
