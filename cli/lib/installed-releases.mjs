// The Dure releases installed on this computer, and the removal of the ones
// nothing uses. `dure install` writes them (cli/lib/dure-cli-promotion.mjs):
// each is a folder under `<install root>/versions/`, `current` links to the
// one the commands run, and a lock guards every change. This module is the
// one owner of taking a release out again, under that lock;
// cli/lib/release-uses.mjs knows what still uses one.
//
// Nothing is removed while any use cannot be read. In order:
// 1. An unused release is checked to be exactly what Dure installed there.
// 2. Every use is read once more.
// 3. Every unused folder is renamed out of `versions/`, where nothing can
//    start from it any more.
// 4. Every use is read a last time, for what started in between. A release in
//    use after all goes back, and so does every one when that cannot be read.
// 5. The rest are deleted.
// So a removal that stops halfway never leaves a broken release in `versions/`.
// What is left outside it is named, and the next cleanup asks again before it
// deletes it.

import { randomBytes } from "node:crypto";
import { chmodSync, lstatSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, rmdirSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { appHome } from "./backend-profiles.mjs";
import { GLOBAL_COMMANDS } from "./backend-install-host.mjs";
import { acquireDureCliMutationLock, releaseDureCliMutationLock } from "./dure-cli-mutation-lock.mjs";
import { ownedVersionMetadata } from "./dure-cli-promotion.mjs";
import { ReleaseUseUnknownError, readReleaseUses } from "./release-uses.mjs";
import { installedRelease } from "./runtime-diagnostics.mjs";

const LOCK_WAIT_MS = 15_000;
const MAX_METADATA_BYTES = 64 * 1024;
const RELEASE_ID = /^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/;
/** A release on its way out: `.remove.<release>.<8 hex digits>`. */
const HOLDING_PREFIX = ".remove.";
/** The same for one that nothing uses any more, as a removal of the backend
 * found after it was out of its place: only deleting it is left, and that can
 * be done without a release that works (`HOST_LEFTOVERS_SCRIPT`). */
const DELETING_PREFIX = ".gone.";
const HOLDING = /^\.(?:remove|gone)\.(.+)\.[0-9a-f]{8}$/;

/** This command cannot act on the releases here. */
export class InstalledReleasesError extends Error {
  constructor(code, message, options) {
    super(message, options);
    this.name = "InstalledReleasesError";
    this.code = code;
  }
}

/**
 * The installed releases of this account, as the CLI at `cliScriptPath` finds
 * them from its own folder. Only the release `current` names may remove
 * others: an older one would apply older rules. Only Linux shows what its
 * processes use (`processes_naming` in crates/hebbian-process-sampler), and
 * only releases count: a development channel's install has its own hooks,
 * which release-uses.mjs does not read.
 */
export function installedReleaseStore({
  cliScriptPath,
  environment = process.env,
  platform = process.platform,
}) {
  if (platform !== "linux") {
    throw new InstalledReleasesError(
      "releases_unsupported",
      "Dure can tell which installed releases are in use only on Linux",
    );
  }
  const own = dirname(dirname(realpathSync(cliScriptPath)));
  const versions = dirname(own);
  const installRoot = dirname(versions);
  if (basename(versions) !== "versions" || installedRelease(cliScriptPath) === null) {
    throw new InstalledReleasesError(
      "releases_not_installed",
      "this dure is not an installed release; run the installed one, ~/.local/bin/dure",
    );
  }
  let current;
  try {
    current = realpathSync(join(installRoot, "current"));
  } catch (cause) {
    throw new InstalledReleasesError("releases_current_unreadable", "the installed release could not be read", { cause });
  }
  if (current !== own) {
    throw new InstalledReleasesError(
      "releases_not_current",
      `this dure is ${basename(own)}, but ${basename(current)} is installed; run ~/.local/bin/dure`,
    );
  }
  const homeDirectory = environment.HOME || homedir();
  return {
    installRoot,
    commandDirectory: join(homeDirectory, ".local", "bin"),
    controlPlane: join(own, "bin", "dure-control-plane"),
    homeDirectory,
    dureHomes: [...new Set([resolve(appHome(environment)), join(homeDirectory, ".dure")])],
  };
}

/** A folder of this account's itself, by its `lstat`: not a link to one. */
const isOwnFolder = (stat) => stat.isDirectory() && stat.uid === process.getuid();

/** The release in folder `id`, as its own metadata names it, or null for a
 * folder that is no release of this account. */
function releaseAt(versions, id) {
  const folder = join(versions, id);
  try {
    if (!RELEASE_ID.test(id) || !isOwnFolder(lstatSync(folder))) return null;
    const metadataPath = join(folder, "install.json");
    const stat = lstatSync(metadataPath);
    if (!stat.isFile() || stat.size > MAX_METADATA_BYTES) return null;
    const metadata = JSON.parse(readFileSync(metadataPath, "utf8"));
    if (metadata.buildId !== id || typeof metadata.packageVersion !== "string") return null;
    return { id, version: metadata.packageVersion, folder };
  } catch {
    return null;
  }
}

function installed({ installRoot }) {
  const versions = join(installRoot, "versions");
  let names;
  try {
    if (!isOwnFolder(lstatSync(versions))) throw new Error("not a folder of this account");
    names = readdirSync(versions).sort();
  } catch (cause) {
    throw new ReleaseUseUnknownError(`${versions} could not be read`, { cause });
  }
  const releases = [];
  const unrecognized = [];
  for (const name of names) {
    const release = releaseAt(versions, name);
    if (release === null) unrecognized.push(name);
    else releases.push(release);
  }
  return { releases, unrecognized };
}

/** Every installed release with why it stays, and the folders that are none. */
function survey(store, options) {
  const { releases, unrecognized } = installed(store);
  const uses = readReleaseUses(store, releases, options);
  return {
    releases: releases.map((release) => ({ ...release, uses: uses.get(release.id) })),
    unrecognized,
  };
}

/** The bytes of the files in `directory`, or null when they cannot be read. */
function treeBytes(directory) {
  let bytes = 0;
  const pending = [directory];
  try {
    while (pending.length > 0) {
      const path = pending.pop();
      const stat = lstatSync(path);
      bytes += stat.size;
      if (stat.isDirectory()) pending.push(...readdirSync(path).map((name) => join(path, name)));
    }
  } catch {
    return null;
  }
  return bytes;
}

/** Let this account move its own folder and change what is in it, whatever
 * its mode. False for anything but a folder. */
function makeWritable(path) {
  const stat = lstatSync(path);
  if (!stat.isDirectory()) return false;
  if ((stat.mode & 0o700) !== 0o700) chmodSync(path, (stat.mode & 0o777) | 0o700);
  return true;
}

function makeFoldersWritable(directory) {
  if (!makeWritable(directory)) return;
  for (const name of readdirSync(directory)) makeFoldersWritable(join(directory, name));
}

/** Delete a tree without following a link in it. Null, or why some is left. */
export function deleteTree(directory) {
  try {
    rmSync(directory, { recursive: true, force: true });
    return null;
  } catch {
    // A folder in it that is not writable. Any other reason shows again below.
  }
  try {
    makeFoldersWritable(directory);
    rmSync(directory, { recursive: true, force: true });
    return null;
  } catch (error) {
    return error?.code ?? "unreadable";
  }
}

/** The releases earlier cleanups took out of `versions/` and did not delete. */
function leftovers({ installRoot }) {
  return readdirSync(installRoot)
    .map((entry) => ({ id: HOLDING.exec(entry)?.[1], folder: join(installRoot, entry) }))
    .filter(({ id, folder }) => id !== undefined && isOwnFolder(lstatSync(folder)))
    // One cut halfway may have lost its metadata; its id starts with its version.
    .map(({ id, folder }) => ({ id, version: id.split("+", 1)[0], folder }));
}

const unused = ({ uses }) => uses.length === 0;

/** The uses that end with the backend on this computer: what the install, the
 * backend and the integrations put there goes with it, and what runs from a
 * release there is stopped first. */
const ENDS_WITH_BACKEND = new Set([
  "current",
  "backend_record",
  "install_backup",
  "published_file",
  "provider_settings",
  "process",
]);

/** Why a release stays when the backend is removed from this computer, as an
 * entry of `listInstalledReleases` tells: the uses that go on without a
 * backend, and whether its files changed. Null when nothing keeps it. */
export function staysWithoutBackend({ uses, changed = false }) {
  const left = uses
    // A link with any other name than Dure's commands have is the person's own.
    .map(({ use, by }) => ({ use, by: use === "command" ? by.filter((path) => !GLOBAL_COMMANDS.includes(basename(path))) : by }))
    .filter(({ use, by }) => by.length > 0 && !ENDS_WITH_BACKEND.has(use));
  return changed || left.length > 0 ? { uses: left, changed } : null;
}

/** `releases` split into the ones that are exactly what Dure installed and the
 * ones that are not, which stay. */
function checkUnchanged(releases) {
  const intact = new Set();
  const changed = [];
  for (const { id, folder } of releases) {
    try {
      ownedVersionMetadata(folder);
      intact.add(id);
    } catch {
      changed.push(id);
    }
  }
  return { intact, changed };
}

/** The installer's own lock. Without it, as on a full disk, nothing changes. */
function lockStore({ installRoot }) {
  try {
    return acquireDureCliMutationLock(installRoot, LOCK_WAIT_MS);
  } catch (cause) {
    throw new InstalledReleasesError(
      "releases_lock_unavailable",
      `nothing was removed, because the installed releases could not be locked (${cause.message})`,
      { cause },
    );
  }
}

/** Move unused releases out of `versions/`: from then on nothing can start
 * from them. Returns the ones that moved, and why another could not. */
function takeOut({ installRoot }, releases) {
  const taken = [];
  const failed = [];
  for (const { id, version, folder } of releases) {
    const holding = join(installRoot, `${HOLDING_PREFIX}${id}.${randomBytes(4).toString("hex")}`);
    try {
      makeWritable(folder);
      renameSync(folder, holding);
      taken.push({ id, version, folder: holding });
    } catch (error) {
      failed.push({ id, path: folder, reason: error?.code ?? "unreadable" });
    }
  }
  return { taken, failed };
}

/**
 * Settle `holdings`, releases that are out of `versions/`, by one more read of
 * what uses them. Nothing can start from them there, so its answer is final:
 * a process that started before the move shows the release's id in its old
 * path or its new one, as both hold it. Each is then deleted, or stays:
 * `recover` gets one that is in use, or whose use is `unknown`, and returns
 * what it became in the report.
 */
function settle(store, holdings, { removeTree, recover, isUnused = unused, mark = ({ folder }) => folder, ...options }) {
  const outcome = { removed: [], kept: [], misplaced: [], unfinished: [], unknown: null };
  if (holdings.length === 0) return outcome;
  let uses = new Map();
  try {
    uses = readReleaseUses(store, holdings, options);
  } catch (error) {
    if (!(error instanceof ReleaseUseUnknownError)) throw error;
    outcome.unknown = error.what;
  }
  for (const holding of holdings) {
    const found = { ...holding, uses: uses.get(holding.id) ?? [] };
    if (outcome.unknown !== null || !isUnused(found)) {
      for (const [list, entry] of Object.entries(recover(found, outcome.unknown))) outcome[list].push(entry);
      continue;
    }
    const bytes = treeBytes(holding.folder);
    const folder = mark(holding);
    const reason = removeTree(folder);
    if (reason === null) outcome.removed.push({ id: holding.id, version: holding.version, bytes });
    else outcome.unfinished.push({ id: holding.id, path: folder, reason });
  }
  return outcome;
}

/** Put a release that was just taken out, and is whole, back in its place. */
function putBack({ installRoot }, { id, version, folder, uses }) {
  const place = join(installRoot, "versions", id);
  try {
    renameSync(folder, place);
    return { kept: { id, version, folder: place, uses } };
  } catch (error) {
    return { misplaced: { id, path: folder, reason: error?.code ?? "unreadable" } };
  }
}

/** Leave an earlier cleanup's leftover where it is: a deletion that was cut
 * may have taken part of it, so it is no release to put back. */
function leave({ id, folder }, unknown) {
  return unknown === null
    ? { misplaced: { id, path: folder, reason: null } }
    : { unfinished: { id, path: folder, reason: "its use is unknown" } };
}

const report = (store, details) => ({
  installRoot: store.installRoot,
  removed: [],
  kept: [],
  changed: [],
  unrecognized: [],
  misplaced: [],
  unfinished: [],
  unknown: null,
  ...details,
});

/**
 * Remove the releases nothing uses. The report names the `removed` ones with
 * their size, the `kept` ones with their uses, the unused ones that are
 * `changed` since Dure installed them, and the folders that are no release.
 * Out of `versions/` but not deleted are the `misplaced` ones, which something
 * uses, and the `unfinished` ones. When a use cannot be read, `unknown` says
 * what and nothing is removed.
 */
export function removeUnusedReleases(store, { deleteTree: removeTree = deleteTree, ...options } = {}) {
  const lock = lockStore(store);
  try {
    // What an earlier cleanup left counts as its removal, not as this one's.
    const { misplaced, unfinished } = settle(store, leftovers(store), {
      removeTree,
      recover: leave,
      ...options,
    });
    let now;
    let checked = { intact: new Set(), changed: [] };
    try {
      now = survey(store, options);
      checked = checkUnchanged(now.releases.filter(unused));
      // The check reads every byte, so a release may have come into use since.
      if (checked.intact.size > 0) now = survey(store, options);
    } catch (error) {
      if (!(error instanceof ReleaseUseUnknownError)) throw error;
      return report(store, { misplaced, unfinished, unknown: error.what });
    }
    const { taken, failed } = takeOut(
      store,
      now.releases.filter((release) => unused(release) && checked.intact.has(release.id)),
    );
    const settled = settle(store, taken, {
      removeTree,
      recover: (release) => putBack(store, release),
      ...options,
    });
    return report(store, {
      removed: settled.removed,
      kept: [...now.releases.filter((release) => !unused(release)), ...settled.kept],
      changed: checked.changed,
      unrecognized: now.unrecognized,
      misplaced: [...misplaced, ...settled.misplaced],
      unfinished: [...unfinished, ...failed, ...settled.unfinished],
      unknown: settled.unknown,
    });
  } finally {
    releaseDureCliMutationLock(lock);
  }
}

/** The programs of `uses` but for this command's own. */
const otherProcesses = (uses) =>
  uses.filter(({ use }) => use === "process").flatMap(({ by }) => by.filter((pid) => pid !== process.pid));

/** Whether a program other than this command runs now from an installed release
 * that nothing else keeps, as `staysWithoutBackend` tells. Also true while that
 * can't be told. */
export function releasesRun(store, options) {
  try {
    const { releases } = installed(store);
    const uses = readReleaseUses(store, releases, options);
    return releases.some(({ id }) =>
      staysWithoutBackend({ uses: uses.get(id) }) === null && otherProcesses(uses.get(id)).length > 0);
  } catch (error) {
    if (error instanceof ReleaseUseUnknownError) return true;
    throw error;
  }
}

/** Take an empty folder away; one with something in it stays. */
function removeIfEmpty(folder) {
  try {
    rmdirSync(folder);
  } catch (error) {
    if (!["ENOTEMPTY", "EEXIST", "ENOENT", "ENOTDIR"].includes(error?.code)) throw error;
  }
}

/**
 * Remove every release from a computer whose backend has stopped for good, by
 * the rule of `staysWithoutBackend`, and then what the install put beside them.
 * A release that a program runs from stays, except for this command's own,
 * which goes last and only when all the others are settled: until then the
 * release in use works, and a removal that stopped can go on with it. The
 * report is `removeUnusedReleases`'s; `kept` has for each what keeps it.
 * `lock` is the installer's, held by the caller.
 */
export function removeReleasesWithBackend(store, { lock, deleteTree: removeTree = deleteTree, ...options }) {
  const { installRoot } = store;
  const own = dirname(dirname(store.controlPlane));
  const isOwn = ({ folder }) => folder === own;
  const keeps = ({ uses }, changed = false) => {
    const processes = otherProcesses(uses);
    const stays = staysWithoutBackend({ uses, changed });
    return stays === null && processes.length === 0
      ? null
      : [...(stays?.uses ?? []), ...(processes.length > 0 ? [{ use: "process", by: processes }] : [])];
  };
  const taking = {
    removeTree,
    isUnused: (release) => keeps(release) === null,
    // Seen unused once nothing can start from it: from here on it only goes.
    mark: ({ folder }) => {
      if (basename(folder).startsWith(DELETING_PREFIX)) return folder;
      const marked = join(installRoot, `${DELETING_PREFIX}${basename(folder).slice(HOLDING_PREFIX.length)}`);
      renameSync(folder, marked);
      return marked;
    },
    ...options,
  };
  const outcome = { removed: [], kept: [], misplaced: [], unfinished: [], unknown: null };
  const add = (settled) => {
    for (const list of ["removed", "kept", "misplaced", "unfinished"]) outcome[list].push(...(settled[list] ?? []));
    outcome.unknown ??= settled.unknown ?? null;
  };
  const ended = () => {
    const kept = outcome.kept.map(({ id, version, folder, uses }) => ({ id, version, folder, uses: keeps({ uses }) ?? [] }));
    return report(store, { ...outcome, kept });
  };
  const take = (releases, reader = store) => {
    const { taken, failed } = takeOut(store, releases);
    const moved = taken.find(({ id }) => id === basename(reader.own ?? ""));
    const from = moved ? { ...store, controlPlane: join(moved.folder, "bin", basename(store.controlPlane)) } : store;
    add(settle(from, taken, { recover: (release) => putBack(store, release), ...taking }));
    add({ unfinished: failed });
  };

  add(settle(store, leftovers(store), { recover: leave, ...taking }));
  if (outcome.unknown !== null) return ended();
  let now;
  try {
    now = survey(store, options);
  } catch (error) {
    if (!(error instanceof ReleaseUseUnknownError)) throw error;
    outcome.unknown = error.what;
    return ended();
  }
  const { intact, changed } = checkUnchanged(now.releases);
  const goes = (release) => keeps(release, !intact.has(release.id)) === null;
  outcome.changed = changed;
  outcome.unrecognized = now.unrecognized;
  outcome.kept = now.releases.filter((release) => !goes(release));
  take(now.releases.filter((release) => goes(release) && !isOwn(release)));
  if (outcome.unknown !== null || outcome.unfinished.length > 0) return ended();
  take(now.releases.filter((release) => goes(release) && isOwn(release)), { own });
  if (outcome.unknown !== null || outcome.unfinished.some(({ path }) => path === own)) return ended();
  // Also where this release stays: without a backend nothing is installed here.
  rmSync(join(installRoot, "current"), { force: true });
  for (const [folder, name] of [["bin", "dure"], ["launcher", "dure.mjs"]]) {
    const stat = lstatSync(join(installRoot, folder), { throwIfNoEntry: false });
    if (stat && isOwnFolder(stat)) rmSync(join(installRoot, folder, name), { force: true });
  }
  releaseDureCliMutationLock(lock);
  for (const folder of ["bin", "launcher", "versions", ""]) removeIfEmpty(join(installRoot, folder));
  return ended();
}

/** The installer's lock on the releases of this computer, for a removal of its
 * backend: `release` gives it back, also when the releases are gone. */
export function holdInstalledReleases(store) {
  const lock = lockStore(store);
  return { lock, release: () => releaseDureCliMutationLock(lock) };
}

/** Every installed release with its size, its uses and whether its files
 * changed, and what earlier cleanups left, changing nothing. */
export function listInstalledReleases(store, options) {
  const { releases, unrecognized } = survey(store, options);
  const { intact } = checkUnchanged(releases);
  const left = leftovers(store);
  const leftUses = left.length > 0 ? readReleaseUses(store, left, options) : new Map();
  return {
    installRoot: store.installRoot,
    releases: releases.map((release) => ({
      ...release,
      bytes: treeBytes(release.folder),
      changed: !intact.has(release.id),
    })),
    unrecognized,
    leftovers: left.map((release) => ({
      ...release,
      uses: leftUses.get(release.id),
      bytes: treeBytes(release.folder),
    })),
  };
}
