// `dure backend remove-here`: takes the Dure backend off this computer. Only
// `dure backend remove` runs it, over SSH and from the release in use there,
// once a person confirmed the plan.
//
// Everything is checked before anything changes, so a removal that has to
// refuse does it while the backend still runs. Then, in this order: Dure's
// entries leave the providers' settings, the boot service goes, the paired
// phones are told, the backend stops, and its files go, the release this
// command runs from last. Each step can run again, so a removal that was cut
// short goes on from what is left.
//
// All the while it holds two locks: the installer's, and the gate that every
// start of a backend passes (crates/dure-app/control-plane/src/start_gate.rs).
// So no backend starts between the last look at its agents and the end.
//
// Every module is loaded before the first file goes: by the end the folder
// they came from is gone.

import {
  accessSync, constants, lstatSync, readFileSync, readdirSync, readlinkSync, renameSync, rmdirSync, statSync, unlinkSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { holdFileLock } from "./account-overlay-lock.mjs";
import { SERVICE } from "./backend-boot-service.mjs";
import { GLOBAL_COMMANDS } from "./backend-install-host.mjs";
import { APP_DATA_FOLDER, REMOVAL_RECORD } from "./backend-remove-host.mjs";
import { pauseSchedules, PHONE_HUB_CAPABILITY, refusalCode, runningAmong, stopsDigest, whatStops } from "./backend-stops.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { settingsCopiesOf } from "./kept-settings-copy.mjs";
import { recordedManagedLocalProfile } from "./local-backend.mjs";
import {
  deleteTree,
  holdInstalledReleases,
  installedReleaseStore,
  listInstalledReleases,
  releasesRun,
  removeReleasesWithBackend,
} from "./installed-releases.mjs";
import { prepareCheckpointHookRemoval, prepareIntegrationUninstall } from "./orchestration-integration-removal.mjs";
import { spawnSync } from "./program-launch.mjs";
import { CONTROL_EXTENSION_LOCATIONS, lastChannel, LIFECYCLE_EXTENSION_LOCATIONS } from "./provider-lifecycle-extensions.mjs";
import { PUBLISHED_FILES } from "./release-uses.mjs";

const REQUEST_DEADLINE_MS = 10_000;
/** How long the backend has to take the request to stop. It stops only once it
 * has sent its answer, so giving up sooner on a slow one would leave it. */
const STOP_ANSWER_MS = 10_000;
/** How long it then has to end, or to turn out to have heard it. */
const STOP_MS = 15_000;
/** For the phone hub, which saves what it gives up: a loaded server can take
 * a while, and nothing is gained by stopping there. */
const PHONES_DEADLINE_MS = 30_000;
/** How long the phones get to hear that this hub is gone. */
const PHONES_TOLD_MS = 5_000;
/** How long a start of the backend that is under way gets to finish. */
const START_GATE_MS = 20_000;
/** How long what the backend ran gets to end after it. */
const ENDING_MS = 10_000;
const GENERATION = /^local-v1-[a-f0-9]{32}$/;
const DIGEST = /^[0-9a-f]{32}$/;

class BackendRemoveHereError extends Error {
  constructor(code, message, options) {
    super(message, options);
    this.name = "BackendRemoveHereError";
    this.code = code;
  }
}

const refuse = (code, message, options) => {
  throw new BackendRemoveHereError(code, message, options);
};

/** What an install keeps in the cache beside its lock: the commands it
 * replaced, and the payload it was cut off from unpacking. */
const INSTALL_LEFTOVER = /^dure-backend-install(-rollback|\.[A-Za-z0-9]{6})$/;
const isMissing = (error) => error?.code === "ENOENT" || error?.code === "ENOTDIR";
const at = (path) => lstatSync(path, { throwIfNoEntry: false });
const isOwn = (stat) => stat.uid === process.getuid();

function entries(folder) {
  try {
    return readdirSync(folder);
  } catch (error) {
    if (isMissing(error)) return [];
    throw error;
  }
}

/** The folders on the way from `home` to `path` must be this account's own,
 * so that no link leads a removal elsewhere, and the last one writable. */
function assertOwnPath(home, path) {
  for (let folder = dirname(path); folder !== home; folder = dirname(folder)) {
    if (!folder.startsWith(`${home}/`)) refuse("backend_remove_path_unsafe", `${path} is outside this account's home`);
    const stat = at(folder);
    if (stat && (!stat.isDirectory() || !isOwn(stat))) {
      refuse("backend_remove_path_unsafe", `${folder} is a link, or belongs to someone else`);
    }
  }
  try {
    accessSync(dirname(path), constants.W_OK | constants.X_OK);
  } catch (cause) {
    refuse("backend_remove_path_readonly", `${dirname(path)} can't be changed by this account (${cause.code})`, { cause });
  }
}

/** What each of Dure's files has to be when it is checked, and again right
 * before it goes. What isn't there any more needs nothing. */
const KINDS = Object.freeze({
  /** A link into the installed releases. */
  command: (path, { installRoots }) => {
    if (!at(path)?.isSymbolicLink()) return false;
    const target = resolve(dirname(path), readlinkSync(path));
    return installRoots.some((root) => target.startsWith(`${root}/`));
  },
  /** A file or link by Dure's own name. */
  file: (path) => isOwn(at(path)) && !at(path).isDirectory(),
  /** A folder by the exact name of one that only Dure writes. */
  folder: (path) => isOwn(at(path)) && at(path).isDirectory(),
});

/** Dure's own files outside the releases, in the order they go. Agents that an
 * app runs on this computer over SSH, without a backend, use none of them:
 * theirs lie in `~/.local/share/dure` and `~/.local/share/hmux`. */
function ownFiles({ home, dureHome, installRoot }) {
  // By the account's own path and by the real one, as `/home` can be a link.
  const place = { home, installRoots: [installRoot, join(home, ".local", "share", basename(installRoot))] };
  const units = join(home, ".config", "systemd", "user");
  const accounts = join(dureHome, "accounts");
  const shared = lastChannel(installRoot, dureHome, entries) ? LIFECYCLE_EXTENSION_LOCATIONS : [];
  const there = (kind, paths) => paths.filter((path) => at(path)).map((path) => ({ kind, path }));
  const service = there("file", [join(units, "default.target.wants", SERVICE), join(units, SERVICE)]);
  const files = [
    // A command by the same name that isn't Dure's stays, and isn't listed.
    ...there("command", GLOBAL_COMMANDS.map((name) => join(home, ".local", "bin", name)))
      .filter(({ path }) => KINDS.command(path, place)),
    ...there("file", entries(dureHome).filter((name) => PUBLISHED_FILES.test(name)).map((name) => join(dureHome, name))
      .filter((path) => !at(path).isDirectory())),
    ...there("folder", [
      join(dureHome, "managed-backend-hooks"),
      ...CONTROL_EXTENSION_LOCATIONS.map((location) => join(dureHome, location)),
      join(dureHome, "runtimes", "claude-code"),
      ...[home, ...entries(accounts).map((name) => join(accounts, name))]
        .flatMap((folder) => shared.map((location) => join(folder, location))),
      ...entries(join(home, ".cache")).filter((name) => INSTALL_LEFTOVER.test(name)).map((name) => join(home, ".cache", name)),
      join(home, ".cache", "dure", "cli-verification"),
    ]),
  ];
  for (const file of [...service, ...files]) assertIsDures(file, place);
  return { service, files, place };
}

function assertIsDures({ kind, path }, place) {
  assertOwnPath(place.home, path);
  if (!KINDS[kind](path, place)) refuse("backend_remove_path_unsafe", `${path} isn't what Dure put there`);
}

/** Deletes one of `ownFiles`, checked again: it can have changed since. */
function removeOwn(file, place) {
  if (!at(file.path)) return;
  assertIsDures(file, place);
  const reason = deleteTree(file.path);
  if (reason !== null) refuse("backend_remove_files_left", `${file.path} couldn't be deleted (${reason}). Delete it yourself, then try again`);
}

/** Takes away the folders Dure made for its own files, once they are empty. */
function removeEmptyParents(files) {
  for (const parent of new Set(files.map(({ path }) => dirname(path)))) {
    if (!["plugins", "extensions", "dure", "runtimes"].includes(basename(parent))) continue;
    try {
      rmdirSync(parent);
    } catch {
      // Something of the person's is in it, or it's gone.
    }
  }
}

/** Keeps any install from changing the releases here until it is given back. */
function holdInstall(store) {
  try {
    return holdInstalledReleases(store);
  } catch (cause) {
    refuse(
      "backend_remove_install_locked",
      `an install holds the releases here. If none runs on this server, delete the folder ${
        join(store.installRoot, ".mutation-lock")}, then try again`,
      { cause },
    );
  }
}

/** Keeps any backend from starting here until it is given back. One that is
 * starting right now has then said so in its descriptor. */
function holdStarts(dureHome, timeoutMs) {
  const busy = "a backend is starting here right now. Try again in a moment";
  let release;
  try {
    release = holdFileLock(join(dureHome, "backend", "backend.start.lock"), {
      label: "the start of a backend", timeoutMs, busy,
    });
  } catch (cause) {
    refuse("backend_remove_starting", cause.message, { cause });
  }
  if (release === null) refuse("backend_remove_unknown", "this server has no flock, which keeps a backend from starting meanwhile");
  return release;
}

/** The file the running backend wrote when it started, as it is now. Any
 * later start writes another one. */
function descriptorStamp(dureHome) {
  const stat = statSync(join(dureHome, "backend", "control-plane.json"), { bigint: true, throwIfNoEntry: false });
  return stat ? `${stat.ino}:${stat.ctimeNs / 1_000_000_000n}` : "";
}

const recordPath = (dureHome) => join(dureHome, "backend", REMOVAL_RECORD);

/** Whether an earlier removal stopped the backend of `generation` and nothing
 * has started since: it had said right before that no agent runs. A stop that
 * wasn't seen through proves nothing, as that backend may have run on. */
function wasStopped({ dureHome, generation, ...here }) {
  try {
    const record = JSON.parse(readFileSync(recordPath(dureHome), "utf8"));
    return record.schemaVersion === 1 && record.stopped === true && record.generation === generation &&
      record.descriptor === descriptorStamp(dureHome) && hasEnded({ dureHome, generation, ...here });
  } catch {
    return false;
  }
}

/** Says which process was told to stop, for `dure backend previous`, and
 * once it did, that the files may go without asking it again. */
function writeRecord(dureHome, generation, stopped) {
  const path = recordPath(dureHome);
  const record = { schemaVersion: 1, generation, descriptor: descriptorStamp(dureHome), stopped };
  writeFileSync(`${path}.next`, `${JSON.stringify(record)}\n`, { mode: 0o600 });
  renameSync(`${path}.next`, path);
}

const dropRecord = (dureHome) => {
  if (at(recordPath(dureHome))) unlinkSync(recordPath(dureHome));
};

/** Whether the backend of `generation` gives up its lock within `withinMs`,
 * which only its end does. It is asked nothing. */
function hasEnded({ controlPlane, dureHome, generation, environment }, withinMs = 0) {
  const { status, error } = spawnSync(
    controlPlane,
    ["await-generation-stopped", "--home", dureHome, "--generation", generation, "--timeout-ms", String(withinMs)],
    { env: environment, stdio: "ignore", timeout: withinMs + 15_000 },
  );
  return !error && status === 0;
}

/** What `dure backend previous` finds here: an older backend that a replacement
 * waits for, or the one that a removal told to stop. Null when it can't tell. */
function previousBackend({ controlPlane, dureHome, environment }) {
  const { stdout } = spawnSync(controlPlane, ["previous-backend", "--home", dureHome], {
    encoding: "utf8", env: environment, timeout: 15_000,
  });
  try {
    return JSON.parse(stdout);
  } catch {
    return null;
  }
}

/** Tells the backend to stop and sees that it did. Its lock is the only proof:
 * one whose answer never came can have heard the request all the same. */
async function stopBackend(here, tell) {
  const refused = await tell(STOP_ANSWER_MS).then(
    ({ result }) => (result?.status === "stopping" ? null : new Error("it doesn't stop")),
    (error) => error,
  );
  if (!hasEnded(here, STOP_MS)) refuseStillRuns(here, { cause: refused });
}

function refuseStillRuns(backend, options) {
  refuse(
    "backend_remove_still_runs",
    "the backend was told to stop and still runs, so its files stay. " +
      // Only a person ends it, with the command that this one shows.
      (previousBackend(backend)?.state === "hung"
        ? "It hung. dure backend previous on that server shows its process and how to end it and no other. Then look at the plan again"
        : "Try again, or restart the server first"),
    options,
  );
}

/** Refuses unless what stops with the backend is what the person was shown,
 * and no agent is in it. Terminals aren't the backend's and go on without it. */
async function assertAsShown(backend, shown) {
  const { sessions, schedules, phones, teams } = await whatStops(backend);
  if ([sessions, schedules, phones, teams].includes(null)) {
    refuse("backend_remove_unknown", "what runs here can't be listed, so agents may be running");
  }
  if (runningAmong(sessions).length > 0) refuse("backend_remove_agents_running", "agents are running here, or may be");
  if (teams.length > 0) refuse("backend_remove_team_hosted", "this backend hosts a team");
  if (stopsDigest({ schedules, phones, teams }) !== shown) {
    refuse("backend_remove_changed", "its schedules or phones have changed since the plan. Look at it again");
  }
  return schedules;
}

/** Phones have already been released. Compare schedules with the last
 * checked list, then with the empty list our own pauses should leave. */
async function beforeShutdown(backend, expected) {
  const { sessions, schedules, enabled } = await whatStops(backend);
  if (sessions === null || runningAmong(sessions).length > 0) {
    refuse("backend_remove_agents_running", "an agent started meanwhile, or may have, so the backend was not stopped");
  }
  if (!schedules || schedules.length !== expected.length || schedules.some((id, index) => id !== expected[index])) {
    refuse("backend_remove_changed", "its schedules have changed or cannot be read. Look at the plan again");
  }
  return enabled;
}

/** Gives up every phone of this computer's hub and waits a moment for them to
 * hear it. Answers with their names, and those that haven't heard. */
async function releasePhones({ profile, request }, wait) {
  if (!profile.expected.capabilities.includes(PHONE_HUB_CAPABILITY)) return { phones: [], untold: [] };
  // Null where the server never had a hub.
  const ask = async (operation, body = {}) => {
    try {
      return (await request(
        profile,
        { operation, body: { schemaVersion: 1, ...body }, requiredCapabilities: [PHONE_HUB_CAPABILITY] },
        { deadlineMs: PHONES_DEADLINE_MS },
      )).result;
    } catch (error) {
      if (refusalCode(error) === "phone_hub_identity_absent") return null;
      // They would get in again with a backend that starts here later.
      if (refusalCode(error) === "phone_hub_removal_unsaved") {
        refuse(
          "backend_remove_phones_unsaved",
          "the phones were cut off, but this server can't save that. Is its disk full? The backend still runs and " +
            "its files stay. Try again",
          { cause: error },
        );
      }
      refuse("backend_remove_phones_failed", `the phone hub here didn't do ${operation} (${refusalCode(error) ?? error.message})`, { cause: error });
    }
  };
  const names = (list) => (Array.isArray(list) ? list.map((entry) => entry?.label ?? entry?.name ?? String(entry)) : []);
  const answer = await ask("phone_hub.disable", { host: true });
  const end = Date.now() + PHONES_TOLD_MS;
  let untold = [];
  do {
    untold = names((await ask("phone_hub.status"))?.untoldPhones);
    if (untold.length === 0) break;
    await wait(250);
  } while (Date.now() < end);
  // Another computer can have drawn a code meanwhile, and a phone come in.
  const last = await ask("phone_hub.devices");
  if (last !== null && (!Array.isArray(last?.devices) || last.devices.length > 0)) {
    refuse("backend_remove_phone_added", "a phone was paired with this server meanwhile. Look at the plan again");
  }
  // Its answer names every phone it gave up, as none has heard of it yet.
  return { phones: names(answer?.untoldPhones), untold };
}

/** Asks this account's systemd, which a server may not have: the service's
 * files go either way. */
function askSystemd(arguments_, environment) {
  spawnSync("systemctl", ["--user", ...arguments_], {
    env: { ...environment, XDG_RUNTIME_DIR: environment.XDG_RUNTIME_DIR ?? `/run/user/${process.getuid()}` },
    stdio: "ignore",
    timeout: 30_000,
  });
}

/** The Dure app starts its backend again where it was used. */
function assertNoApp(home, { XDG_DATA_HOME }) {
  const used = [join(home, ".local", "share"), XDG_DATA_HOME].filter(Boolean)
    .map((folder) => join(folder, APP_DATA_FOLDER)).find((folder) => at(folder));
  if (used) refuse("backend_remove_app_installed", `the Dure app is or was used in this account (${used})`);
}

/**
 * Removes the backend that `generation` names from this computer, with the
 * schedules and phones whose digest is `stops`. `onStep` hears each step as it
 * begins. Answers with what went, what stayed and why.
 */
export async function removeBackendHere({
  cliScriptPath,
  channel,
  generation,
  stops,
  environment = process.env,
  onStep = () => {},
  request = performBackendProfileRequest,
  wait = (ms) => new Promise((done) => setTimeout(done, ms)),
  store = installedReleaseStore({ cliScriptPath, environment }),
  releases = {},
  systemd = askSystemd,
  startGateMs = START_GATE_MS,
  platform = process.platform,
}) {
  if (platform !== "linux") refuse("backend_remove_host_unsupported", "only a Linux server's backend can be removed this way");
  const home = resolve(store.homeDirectory);
  const [dureHome] = store.dureHomes;
  const here = { controlPlane: store.controlPlane, dureHome, generation, environment };
  const lock = holdInstall(store);
  let openGate = () => {};
  try {
    assertNoApp(home, environment);
    const removeIntegrations = prepareIntegrationUninstall({
      cliScriptPath, channel, homeDirectory: home, dureHome, global: true, approval: true, action: "uninstall",
    });
    const removeCheckpointHooks = prepareCheckpointHookRemoval({ homeDirectory: home });
    const own = ownFiles({ home, dureHome, installRoot: store.installRoot });
    assertOwnPath(home, recordPath(dureHome));
    // Throws while anything that can use a release can't be read.
    listInstalledReleases(store, releases);

    const profile = recordedManagedLocalProfile(environment);
    if (profile === null || profile.expected.generation !== generation) {
      refuse("backend_remove_changed", "the backend here isn't the one the plan was made for any more");
    }
    openGate = holdStarts(dureHome, startGateMs);
    const ping = { operation: "backend.ping", body: { schemaVersion: 1 } };
    const answer = await request(profile, ping, { deadlineMs: REQUEST_DEADLINE_MS }).catch(() => null);
    let backend = null;
    if (answer) {
      const { capabilities } = answer.backend;
      backend = { profile: { ...profile, expected: { ...profile.expected, capabilities } }, request };
      // It runs, so what an earlier removal wrote says nothing of it any more.
      dropRecord(dureHome);
      // One that hasn't taken over yet can't be told to stop.
      if (previousBackend(here)?.state !== "none") {
        refuse(
          "backend_remove_older_in_way",
          "an older backend is still in the way of this one. dure backend previous on this server shows it, and what to do",
        );
      }
      await assertAsShown(backend, stops);
    } else if (!wasStopped(here)) {
      refuse("backend_remove_backend_silent", "the backend here doesn't answer, so agents may be running that can't be listed");
    }

    await onStep("settings");
    removeCheckpointHooks();
    removeIntegrations();

    await onStep("service");
    if (own.service.length > 0) {
      systemd(["disable", SERVICE], environment);
      for (const file of own.service) removeOwn(file, own.place);
      systemd(["daemon-reload"], environment);
    }

    let told = { phones: [], untold: [] };
    if (backend) {
      await onStep("phones");
      const schedules = await assertAsShown(backend, stops);
      told = await releasePhones(backend, wait);
      await onStep("backend");
      const enabled = await beforeShutdown(backend, schedules);
      if (enabled.length) {
        const { stopError } = await pauseSchedules(backend, enabled);
        if (stopError) refuse("backend_remove_stopped", stopError);
        await beforeShutdown(backend, []);
      }
      writeRecord(dureHome, generation, false);
      await stopBackend(here, (deadlineMs) =>
        request(profile, { operation: "backend.shutdown", body: { schemaVersion: 2, mode: "stop" } }, { deadlineMs }));
    }
    writeRecord(dureHome, generation, true);

    await onStep("files");
    // The backend gives up its lock a moment before its process ends.
    for (const end = Date.now() + ENDING_MS; releasesRun(store, releases) && Date.now() < end; ) await wait(250);
    for (const file of own.files) removeOwn(file, own.place);
    removeEmptyParents(own.files);
    const left = removeReleasesWithBackend(store, { ...releases, lock: lock.lock });
    if (left.unknown !== null) {
      refuse("backend_remove_unknown", `its releases stay, as it can't be told what uses them (${left.unknown}). Try again`);
    }
    if (left.unfinished.length > 0) {
      const paths = left.unfinished.map(({ path, reason }) => `${path} (${reason})`).join(", ");
      refuse("backend_remove_files_left", `these couldn't be deleted: ${paths}. Delete them yourself, then try again`);
    }
    dropRecord(dureHome);
    return { releases: left, settingsCopies: keptSettings(home), phones: told.phones, untoldPhones: told.untold };
  } finally {
    openGate();
    lock.release();
  }
}

/** The copies that stay of Codex's settings from before Dure changed them. The
 * removal makes one itself where the Dure that changed them made none yet. */
function keptSettings(home) {
  try {
    return settingsCopiesOf(join(home, ".codex", "config.toml")).map((name) => `~/.codex/${name}`);
  } catch {
    return [];
  }
}

const HERE = "dure.backend.remove_here";

/** What the command says on `stdout`, a line at a time, and whether anyone
 * still hears it. Until the backend has stopped, a lost connection ends the
 * removal before its next step. From then on it finishes by itself, as nothing
 * but it can. */
export function removalVoice(stdout) {
  let heard = true;
  const lose = () => {
    heard = false;
  };
  stdout.on("error", lose);
  const say = (line) =>
    new Promise((done) => {
      stdout.write(`${JSON.stringify(line)}\n`, (error) => {
        if (error) lose();
        done();
      });
    });
  return {
    say,
    lose,
    onStep: async (step) => {
      await say({ kind: `${HERE}.step`, step });
      if (!heard && step !== "files") refuse("backend_remove_connection_lost", "the connection ended, so this stopped there");
    },
  };
}

/** `dure backend remove-here --generation <G> --stops <D>`: a line for each
 * step as it begins, then the report, or why it stopped. */
export async function runBackendRemoveHereCommand(opts, { cliScriptPath, channel, fail }) {
  const [, flag, generation, also, stops] = opts.rest;
  if (opts.rest.length !== 5 || flag !== "--generation" || !GENERATION.test(generation) || also !== "--stops" || !DIGEST.test(stops)) {
    fail("Usage: dure backend remove-here --generation <GENERATION> --stops <DIGEST>. `dure backend remove` runs it on the server");
  }
  const voice = removalVoice(process.stdout);
  for (const signal of ["SIGHUP", "SIGPIPE"]) process.on(signal, voice.lose);
  try {
    const report = await removeBackendHere({ cliScriptPath, channel, generation, stops, onStep: voice.onStep });
    await voice.say({ kind: HERE, ...report });
  } catch (error) {
    const message = error?.message ?? String(error);
    const code = refusalCode(error) ?? "backend_remove_failed";
    // The transport's sentence for a refusal doesn't say which it was.
    await voice.say({ kind: `${HERE}.error`, error: { code, message: error?.details?.code ? `${message}: ${code}` : message } });
    process.exitCode = 1;
  }
}
