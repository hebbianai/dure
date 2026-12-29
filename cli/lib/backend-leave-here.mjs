// `dure backend leave-here`: what Dure's uninstaller on Windows runs, from the
// copy of `dure` in the app's own folder. It takes away what the app put
// elsewhere: Dure's entries in the providers' settings first, while the
// programs they name are still there, then the backend and whatever else runs
// from Dure's folders, then those folders. What the person made stays: the
// rest of `~/.dure`, with its agents, conversations and sign-ins.
//
// It ends every agent, so it runs from that copy alone. There the person has
// already said yes and the app is on its way out: a step that fails is reported
// and the next one goes on.

import { lstatSync, readdirSync, realpathSync, rmdirSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { basename, isAbsolute, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { appHome } from "./backend-profiles.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { recordedManagedLocalProfile } from "./local-backend.mjs";
import { prepareCheckpointHookRemoval, prepareIntegrationUninstall } from "./orchestration-integration-removal.mjs";
import { selectedProviders } from "./orchestration-integration-target.mjs";
import { spawnSync } from "./program-launch.mjs";
import { CONTROL_EXTENSION_LOCATIONS, WINDOWS_LIFECYCLE_EXTENSION_LOCATIONS } from "./provider-lifecycle-extensions.mjs";
import { PUBLISHED_FILES } from "./release-uses.mjs";
import { removeWindowsCliPath } from "./windows-cli-path.mjs";

/** How long the backend has to take the request, and to end after it. What
 * doesn't is ended with the other programs. */
const STOP_ANSWER_MS = 5_000;
const STOP_MS = 5_000;
const PROGRAMS_MS = 30_000;

const isMissing = (error) => error?.code === "ENOENT" || error?.code === "ENOTDIR";

function entries(folder) {
  try {
    return readdirSync(folder);
  } catch (error) {
    if (isMissing(error)) return [];
    throw error;
  }
}

/** Where the app keeps its own copy of this file (tauri.windows.conf.json). */
const APPS_COPY = /[\\/]resources[\\/]dure-cli[\\/]versions[\\/][^\\/]+[\\/]bin[\\/]lib[\\/][^\\/]+$/iu;

/** Whether `script` is the app's own copy, by its real path. The `dure` that
 * agents and terminals run lies in the releases, a development build's in
 * their `channels`. */
function isAppsCopy(script, { home, dureHome }) {
  const real = realpathSync.native(script);
  const isIn = (folder) => {
    if (!lstatSync(folder, { throwIfNoEntry: false })) return false;
    const way = relative(realpathSync.native(folder), real);
    return !isAbsolute(way) && !way.startsWith("..");
  };
  const share = join(home, ".local", "share");
  return APPS_COPY.test(real) && ![join(share, "hebbian-ide-cli"), join(share, "hmux"), dureHome].some(isIn);
}

const isFolder = (path) => lstatSync(path, { throwIfNoEntry: false })?.isDirectory() ?? false;

/** What goes. Another channel is a development build: it keeps its state in
 * `channels` of Dure's home and its `dure`, where it installs one, in
 * `channels` of the releases. It shares the terminals' programs and Claude's
 * with this install, so those stay then. */
export function whatGoes({ home, dureHome, localAppData }) {
  const share = join(home, ".local", "share");
  const releases = join(share, "hebbian-ide-cli");
  const alone = [releases, dureHome].every((folder) => entries(join(folder, "channels")).length === 0);
  return {
    alone,
    programs: alone
      ? [releases, join(share, "hmux"), join(dureHome, "runtimes", "claude-code")]
      : ["versions", "bin"].map((name) => join(releases, name)),
    others: [
      ...(alone ? [] : ["current", "launcher"].map((name) => join(releases, name))),
      // Files, and one folder: a person's own folder can have such a name too.
      ...entries(dureHome).filter((name) => PUBLISHED_FILES.test(name)).map((name) => join(dureHome, name))
        .filter((path) => !isFolder(path) || basename(path).startsWith(".command-bridges-")),
      join(dureHome, "managed-backend-hooks"),
      ...CONTROL_EXTENSION_LOCATIONS.map((location) => join(dureHome, location)),
      ...WINDOWS_LIFECYCLE_EXTENSION_LOCATIONS.map((location) => join(home, location)),
      ...(localAppData ? [join(localAppData, "hebbian-ide-cli")] : []),
    ],
  };
}

/** Ends every program whose file lies in one of `folders`. Windows keeps such a
 * file, and names it by its real path. A program by the same name from
 * elsewhere isn't Dure's. */
export function endProgramsIn(folders, { environment = process.env, run = spawnSync } = {}) {
  const powershell = join(environment.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
  const script =
    "$folders = $env:DURE_LEAVES | ConvertFrom-Json; " +
    "Get-CimInstance Win32_Process | Where-Object { $path = $_.ExecutablePath; $path -and " +
    "($folders | Where-Object { $path.StartsWith($_, [StringComparison]::OrdinalIgnoreCase) }) } | " +
    "ForEach-Object { $null = Invoke-CimMethod -InputObject $_ -MethodName Terminate }";
  const places = folders.filter((folder) => lstatSync(folder, { throwIfNoEntry: false }))
    .flatMap((folder) => [folder, realpathSync.native(folder)]);
  const ended = run(powershell, ["-NoProfile", "-NonInteractive", "-Command", script], {
    encoding: "utf8",
    env: { ...environment, DURE_LEAVES: JSON.stringify(places.map((folder) => `${folder}\\`)) },
    timeout: PROGRAMS_MS,
    windowsHide: true,
  });
  if (ended.error) throw ended.error;
  if (ended.status !== 0) throw new Error(ended.stderr?.trim() || `PowerShell ended with ${ended.status}`);
}

/** Deletes `path` and never follows a link in it. A program that has just ended
 * can hold its file a little longer: up to four seconds. */
function remove(path) {
  if (!lstatSync(path, { throwIfNoEntry: false })) return;
  rmSync(path, { recursive: true, force: true, maxRetries: 8, retryDelay: 100 });
}

function removeWhenEmpty(folder) {
  if (isFolder(folder) && entries(folder).length === 0) rmdirSync(folder);
}

/** Asks the backend to stop, which writes down that it did, and gives it a
 * moment. */
async function stopBackend({ environment, request, wait }) {
  const profile = recordedManagedLocalProfile(environment);
  if (profile === null) return;
  const ask = (operation, body, deadlineMs) => request(profile, { operation, body }, { deadlineMs });
  if (!(await ask("backend.ping", { schemaVersion: 1 }, STOP_ANSWER_MS).catch(() => null))) return;
  await ask("backend.shutdown", { schemaVersion: 2, mode: "stop" }, STOP_ANSWER_MS);
  for (const end = Date.now() + STOP_MS; Date.now() < end; await wait(250)) {
    if (!(await ask("backend.ping", { schemaVersion: 1 }, 1_000).catch(() => null))) return;
  }
}

/** Takes Dure off this account, and answers with what couldn't be done.
 * Refuses before the first step unless `script` is the app's own copy. */
export async function leaveHere({
  environment = process.env,
  home = homedir(),
  dureHome = appHome(environment),
  request = performBackendProfileRequest,
  wait = (ms) => new Promise((done) => setTimeout(done, ms)),
  endPrograms = endProgramsIn,
  removeFromPath = removeWindowsCliPath,
  script = fileURLToPath(import.meta.url),
} = {}) {
  if (!isAppsCopy(script, { home, dureHome })) {
    throw new Error("dure backend leave-here ends every agent and removes Dure's programs. Only Dure's uninstaller runs it, from the app's own folder. Nothing was changed.");
  }
  const failed = [];
  const step = async (what, work) => {
    try {
      await work();
    } catch (error) {
      failed.push({ what, why: error?.message ?? String(error) });
    }
  };
  for (const [provider] of selectedProviders()) {
    await step(`${provider}'s settings`, () =>
      prepareIntegrationUninstall({
        provider, homeDirectory: home, dureHome, global: true, approval: true, action: "uninstall",
      })());
  }
  await step("the hook of an older dure", () => prepareCheckpointHookRemoval({ homeDirectory: home })());
  const { alone, programs, others } = whatGoes({ home, dureHome, localAppData: environment.LOCALAPPDATA });
  // A development build's may be the one that answers. This install's ends below.
  if (alone) await step("the backend", () => stopBackend({ environment, request, wait }));
  await step("the programs that still run", () => endPrograms(programs, { environment }));
  await step("the user PATH", () => removeFromPath(home));
  // The small ones first: a program that stays in use takes its time.
  for (const path of [...others, ...programs]) await step(path, () => remove(path));
  await step("an empty folder", () => removeWhenEmpty(join(dureHome, "runtimes")));
  return failed;
}

/** `dure backend leave-here`, for the uninstaller alone. */
export async function runBackendLeaveHereCommand(opts, { fail }) {
  if (opts.rest.length !== 1) fail("Usage: dure backend leave-here");
  if (process.platform !== "win32") fail("dure backend leave-here is what Dure's uninstaller on Windows runs");
  const failed = await leaveHere().catch((error) => fail(error.message));
  for (const { what, why } of failed) console.error(`${what}: ${why}`);
  if (failed.length > 0) process.exitCode = 1;
}
