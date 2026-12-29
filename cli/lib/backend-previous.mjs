// `dure backend previous` shows the older backend a replacement still waits
// for, and `dure backend end-previous` ends its process once a person decided
// to (#1995). The control plane of this CLI's own bundle makes every check and
// sends the signals (crates/dure-app/control-plane/src/previous_backend.rs);
// this runs it and says what it found. Only the message of an activation that
// waits and the app's Settings lead here: no agent guide or MCP tool does.

import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { BACKEND_COMMANDS } from "./backend-commands-help.mjs";
import { commandUsage } from "./command-help.mjs";
import { appHome } from "./backend-profiles.mjs";
import { quoteArgument } from "./dure-command-line.mjs";
import { resolveLocalBackendExecutable } from "./local-backend.mjs";
import { iso } from "./owner-record.mjs";
import { comparePackageVersions } from "./package-version.mjs";
import { execFile } from "./program-launch.mjs";
import { cliPackageVersion, currentChannelLauncher } from "./runtime-diagnostics.mjs";

const API_VERSION = "dure.backend-previous/v1";
const MAX_OUTPUT_BYTES = 64 * 1024;
// Above the control plane's own limits: 5 s for an answer, and 69 s for an end.
const READ_TIMEOUT_MS = 15_000;
const END_TIMEOUT_MS = 90_000;
/** A process token as `previous` prints it. */
const PROCESS = /^[a-z0-9-]{1,64}:[a-z0-9:]{1,128}$/;

/** What each failed check says, as the app says it. */
const FAILED_CHECKS = Object.freeze({
  process: "its process can't be read, or isn't the one Dure recorded",
  owner: "it belongs to another user",
  executable: "it runs another program",
  start: "its start time doesn't match",
  lock: "it doesn't have this backend's lock file open",
});

/** Where an end stands, as the app says it. */
const STAGES = Object.freeze({
  asking: "Asking the older backend once more, for up to 32 s…",
  ending: "Ending it…",
});

/** Once the new backend is in its place, it stops the older one itself. */
const ASKED_BY_THE_NEW_ONE = "The new one keeps asking it to stop, and takes over by itself once it has.";
/** The way out of every wait that nothing else here ends. */
const RESTART = "If it stays, restarting this computer ends it.";
const ENDING = "The app or another terminal is already ending it, or is asking it once more. Nothing was ended here.";
const REFUSALS = Object.freeze({
  none: () => "No older backend is in the way. Nothing was ended.",
  starting: () => "A backend is starting on this computer. Nothing was ended; try again shortly.",
  ending: () => ENDING,
  unreachable: () => "The older backend still listens, but this shell can't reach its socket to ask whether it hung. " +
    `Nothing was ended; try from another terminal. ${RESTART}`,
  answers: (cli, switched) => `The older backend answers. ${switched ? ASKED_BY_THE_NEW_ONE : cli.usualWay} ${RESTART}`,
  unverified: ({ dure }) =>
    `Dure can't confirm it's the same process any more. \`${dure} backend previous\` says which check failed.`,
  changed: ({ dure }) => `Another process is there now than the one named. \`${dure} backend previous\` shows it.`,
});

class PreviousBackendError extends Error {
  constructor(message, options) {
    super(message, options);
    this.code = "backend_previous_failed";
  }
}

/** The stage a line of the control plane's stderr names, or undefined. */
function stageOf(line) {
  try {
    const { schemaVersion, stage } = JSON.parse(line);
    return schemaVersion === 1 && Object.hasOwn(STAGES, stage) ? stage : undefined;
  } catch {
    return undefined;
  }
}

/** What the control plane's `command` prints about this computer's older
 * backend, with `onStage` told each stage as it starts. Throws when it can't
 * run or says something else. */
async function askControlPlane(command, arguments_, timeout, { cliScriptPath, environment = process.env }, onStage) {
  let failure;
  const stdout = await new Promise((resolve, reject) => {
    const child = execFile(
      resolveLocalBackendExecutable(cliScriptPath, environment),
      [command, "--home", appHome(environment), ...arguments_],
      { encoding: "utf8", env: environment, maxBuffer: MAX_OUTPUT_BYTES, timeout, windowsHide: true },
      (cause, output) => {
        if (!cause) return resolve(output);
        const ended = Number.isInteger(cause.code) ? `status ${cause.code}` : cause.message;
        const why = cause.killed && cause.signal ? "it took too long" : failure || ended;
        reject(new PreviousBackendError(`this computer's older backend could not be read: ${why}`, { cause }));
      },
    );
    if (child) createInterface({ input: child.stderr }).on("line", (line) => {
      const stage = stageOf(line);
      if (stage) onStage?.(stage);
      else failure = line.trim() || failure;
    });
  });
  try {
    return JSON.parse(stdout);
  } catch (cause) {
    throw new PreviousBackendError("the control plane answered with something this CLI can't read", { cause });
  }
}

const atHome = (path) => {
  const home = homedir();
  return path?.startsWith(`${home}/`) ? `~${path.slice(home.length)}` : path;
};

const INSTALLED = Object.freeze({
  dure: "dure",
  usualWay: "`dure backend activate` stops it the usual way.",
  afterEnd: "`dure backend activate` puts the current one in its place.",
});

/** How to name this CLI in a command, and what finishes the replacement. A
 * failed server update leaves the server with its older `dure`, which may not
 * know these commands, while the newer one that the update brought runs this. */
function thisCli({ cliScriptPath, environment }) {
  const installed = currentChannelLauncher(cliScriptPath, environment)?.packageVersion;
  if (!(comparePackageVersions(installed, cliPackageVersion(cliScriptPath)) < 0)) return INSTALLED;
  const update = "To finish the update, run it again from your own computer.";
  return { dure: quoteArgument(join(dirname(cliScriptPath), "dure")), usualWay: update, afterEnd: update };
}

function formatPreviousBackend(previous, cli) {
  if (previous.state === "none") return "No older backend is in the way.";
  const facts = [
    "An older Dure backend is still running.",
    ...(previous.release ? [`  release: Dure ${previous.release}`] : []),
    ...(previous.processId ? [`  process: ${previous.processId}`] : []),
    ...(previous.startedAtMs ? [`  started: ${iso(previous.startedAtMs)}`] : []),
    ...(previous.executable ? [`  program: ${atHome(previous.executable)}`] : []),
  ];
  if (previous.state === "answers") {
    return [...facts, `It answers. ${previous.switched ? ASKED_BY_THE_NEW_ONE : cli.usualWay} ${RESTART}`].join("\n");
  }
  if (previous.state === "unreachable") {
    return [...facts, "It still listens, but this shell can't reach its socket, so Dure can't tell whether it hung.",
      `Run this from another terminal, outside any sandbox. ${RESTART}`].join("\n");
  }
  if (previous.beingEnded) return [...facts, ENDING].join("\n");
  if (previous.state === "hung") {
    return [
      ...facts,
      "It doesn't answer, so the current backend can't take over.",
      "If the person at this computer wants it ended, this ends that process only. Agents in terminals",
      "keep running; a Chat reply it was still running stops. It is asked once more first, for up to 32 s:",
      `  ${cli.dure} backend end-previous --process ${previous.process}`,
    ].join("\n");
  }
  const failed = previous.checks?.filter(({ ok }) => !ok) ?? [];
  return [
    ...facts,
    `Dure can't confirm it's the same process: ${
      failed.map(({ check }) => FAILED_CHECKS[check] ?? check).join("; ") || "it changed while it was read"}.`,
    ...failed.flatMap(({ check, recorded, found }) =>
      recorded || found ? [`  ${check}: recorded ${recorded ?? "nothing"}, found ${found ?? "nothing"}`] : []),
    `So it won't end it. ${RESTART}`,
  ].join("\n");
}

export function formatEndPrevious({ outcome, release, signal, reason, switched }, cli = INSTALLED) {
  switch (outcome) {
    case "ended":
      return `Ended the older backend${release ? ` (Dure ${release})` : ""} with ${signal}. ${
        switched ? "The new one takes over by itself." : cli.afterEnd}`;
    case "stillRunning":
      return "Dure told it to stop, but it still holds its lock, so the current backend can't take over yet. " +
        RESTART;
    default:
      return `${REFUSALS[reason]?.(cli, switched) ?? "Nothing was ended."}${signal ? ` It was sent ${signal} before that.` : ""}`;
  }
}

async function report(opts, kind, perform, format, context) {
  const { stdout = process.stdout, stderr = process.stderr } = context;
  // Whoever asked may go away; a failed write doesn't stop an end halfway.
  stderr.on?.("error", () => {});
  const onStage = (stage) => stderr.write(
    `${opts.json ? JSON.stringify({ schemaVersion: 1, kind: `${kind}.progress`, stage }) : STAGES[stage]}\n`);
  try {
    const value = await perform(onStage);
    stdout.write(`${opts.json ? JSON.stringify({ ...value, schemaVersion: 1, apiVersion: API_VERSION, kind }) : format(value, thisCli(context))}\n`);
    if (value.outcome !== undefined && value.outcome !== "ended") process.exitCode = 1;
  } catch (error) {
    const failure = { code: error?.code ?? "backend_previous_failed", message: error?.message ?? String(error) };
    if (opts.json) {
      stdout.write(`${JSON.stringify({ schemaVersion: 1, apiVersion: API_VERSION, kind: `${kind}.error`, error: failure })}\n`);
    } else stderr.write(`\x1b[31m${failure.code}: ${failure.message}\x1b[0m\n`);
    process.exitCode = 2;
  }
}

/** `dure backend previous`: the older backend in the way, if any. */
export async function runBackendPreviousCommand(opts, context) {
  if (opts.rest.length !== 1 || opts.backendSpecified) context.fail(`Usage: ${commandUsage(BACKEND_COMMANDS, "previous")}`);
  await report(opts, "dure.backend.previous",
    () => askControlPlane("previous-backend", [], READ_TIMEOUT_MS, context), formatPreviousBackend, context);
}

/** `dure backend end-previous --process TOKEN`: ends exactly that process. */
export async function runBackendEndPreviousCommand(opts, context) {
  const [, flag, token] = opts.rest;
  if (flag === "--process" && token === undefined) context.fail("--process needs the token from dure backend previous.");
  if (opts.rest.length !== 3 || flag !== "--process" || !PROCESS.test(token) || opts.backendSpecified) {
    context.fail(`Usage: ${commandUsage(BACKEND_COMMANDS, "end-previous")}`);
  }
  await report(opts, "dure.backend.end_previous",
    (onStage) => askControlPlane("end-previous-backend", ["--process", token], END_TIMEOUT_MS, context, onStage),
    formatEndPrevious, context);
}
