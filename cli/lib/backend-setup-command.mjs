import { APP_SSH_HOST_ID_SOURCE, PROVIDER_SIGN_IN_NEXT } from "./app-ssh-hosts.mjs";
import {
  addSshBackendProfile,
  backendProfileAddErrorReport,
  formatBackendProfileAddReport,
  lookupAppSshHost,
  parseBackendProfileAddArguments,
} from "./backend-profile-add.mjs";
import { loadBackendProfilesWithDefault } from "./local-backend.mjs";

// Commands that set up a backend. `profiles add` pins the backend already
// running on a registered app SSH host; `backend install` installs this CLI's
// release there first. Both read the host from the connected app and report
// the same way. `backend update` installs this CLI's release on the host a
// profile reaches, through that profile alone. `backend prepare` runs on the
// backend's own host.

export const PROFILES_ADD_USAGE = "dure profiles add <ID> --host <APP_SSH_HOST_ID> [--json]";
export const BACKEND_INSTALL_USAGE =
  "dure backend install <ID> --host <APP_SSH_HOST_ID> [--allow-downgrade] [--json]";
const BACKEND_UPDATE_USAGE = "dure backend update <ID> [--json]";
const BACKEND_PREPARE_USAGE = "dure backend prepare [--json]";

const PROGRESS = Object.freeze({
  download: ({ name }) => `Downloading and verifying ${name}…`,
  install: () => "Installing it on the host and starting its backend…",
  connect: () => "Connecting to the new backend…",
  check: () =>
    "Setting its start at boot, downloading the Claude chat runtime there and checking what else it needs…",
});

const HELP_ARGUMENTS = new Set(["-h", "--help"]);

/** Run `perform` and print its report, or its error report and exit 2. */
async function reportOutcome(opts, perform, { format, errorReport }) {
  try {
    const report = await perform();
    process.stdout.write(`${opts.json ? JSON.stringify(report) : format(report)}\n`);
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
const progressFor = (opts) => {
  process.stderr.on("error", () => {});
  return (event) => {
    process.stderr.write(
      `${opts.json ? JSON.stringify(backendSetupProgress(event)) : PROGRESS[event.stage](event)}\n`,
    );
  };
};

/** The JSON line a stage prints: `stage`, and the package name while it downloads. */
export function backendSetupProgress({ stage, name }) {
  return {
    schemaVersion: 1,
    kind: "dure.backend.install.progress",
    stage,
    ...(name === undefined ? {} : { name }),
  };
}

/** `context`: the CLI's `fail`, script path, app descriptor and release version.
 * `flags` are the boolean options this command takes besides `--json`. */
async function runHostCommand(opts, context, usage, { perform, format, errorReport, flags = [] }) {
  const args = opts.rest.slice(1);
  const help = `Usage: ${usage}\n${APP_SSH_HOST_ID_SOURCE}\n${PROVIDER_SIGN_IN_NEXT}`;
  if (args.some((arg) => HELP_ARGUMENTS.has(arg))) {
    process.stdout.write(`${help}\n`);
    return;
  }
  const request = parseBackendProfileAddArguments(args.filter((arg) => !flags.includes(arg)));
  if (!request || opts.backendSpecified) context.fail(help);
  await reportOutcome(
    opts,
    () =>
      perform(request, {
        ...Object.fromEntries(flags.map((flag) => [optionName(flag), args.includes(flag)])),
        loadCatalog: () =>
          loadBackendProfilesWithDefault({
            bootstrapMissing: true,
            cliScriptPath: context.cliScriptPath,
          }),
        lookupHost: (hostId) =>
          lookupAppSshHost(hostId, { descriptor: context.loadServer() }),
        packageVersion: context.packageVersion,
        onProgress: progressFor(opts),
      }),
    { format, errorReport },
  );
}

/** `--allow-downgrade` as `allowDowngrade`. */
function optionName(flag) {
  return flag.slice(2).replace(/-([a-z])/g, (_match, letter) => letter.toUpperCase());
}

/** `dure profiles add <ID> --host <HOST>`: pin a backend already running there. */
export function runProfilesAddCommand(opts, context) {
  return runHostCommand(opts, context, PROFILES_ADD_USAGE, {
    perform: addSshBackendProfile,
    format: formatBackendProfileAddReport,
    errorReport: backendProfileAddErrorReport,
  });
}

/** `dure backend install <ID> --host <HOST>`: install this release there, then pin it. */
export async function runBackendInstallCommand(opts, context) {
  const { backendInstallErrorReport, formatBackendInstallReport, installSshBackend } =
    await import("./backend-install.mjs");
  return runHostCommand(opts, context, BACKEND_INSTALL_USAGE, {
    perform: installSshBackend,
    format: formatBackendInstallReport,
    errorReport: backendInstallErrorReport,
    flags: ["--allow-downgrade"],
  });
}

/** `dure backend update <ID>`: install this release on the host profile `<ID>`
 * reaches, then pin it again. */
export async function runBackendUpdateCommand(opts, context) {
  const args = opts.rest.slice(1);
  if (args.length !== 1 || args[0].startsWith("-") || opts.backendSpecified) {
    context.fail(`Usage: ${BACKEND_UPDATE_USAGE}`);
  }
  const { backendInstallErrorReport, formatBackendInstallReport, updateSshBackend } = await import(
    "./backend-install.mjs"
  );
  await reportOutcome(
    opts,
    () =>
      updateSshBackend(
        { profileId: args[0] },
        { packageVersion: context.packageVersion, onProgress: progressFor(opts) },
      ),
    { format: formatBackendInstallReport, errorReport: backendInstallErrorReport },
  );
}

/** `dure backend prepare`: download what this host's agents need ahead of their first turn. */
export async function runBackendPrepareCommand(opts, { cliScriptPath, fail }) {
  if (opts.rest.length !== 1 || opts.backendSpecified) fail(`Usage: ${BACKEND_PREPARE_USAGE}`);
  const { claudeChatRuntimeDependency, prepareClaudeChatRuntime } = await import(
    "./claude-chat-runtime.mjs"
  );
  const dependencies = [
    claudeChatRuntimeDependency(await prepareClaudeChatRuntime({ cliScriptPath })),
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

/** `dure backend team-trial`: offer this computer team chat for an internal trial. */
export async function runBackendTeamTrialCommand(opts, context) {
  const { runBackendTeamTrialCommand: run } = await import("./backend-team-trial.mjs");
  process.exitCode = await run(opts, context);
}
