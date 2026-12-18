// The Dure releases installed on this computer, and the removal of the ones
// nothing uses. `dure install` writes them (cli/lib/dure-cli-promotion.mjs):
// each is a folder under `<install root>/versions/`, `current` links to the
// one the commands run, and a lock guards every change. This module is the
// one owner of taking a release out again; cli/lib/release-uses.mjs knows what
// still uses one.
//
// Nothing is removed while any use cannot be read. In order:
// 1. An unused release is checked to be exactly what Dure installed there.
// 2. Every use is read once more.
// 3. Every unused folder is renamed out of `versions/`, where nothing can
//    start from it any more.
// 4. Every use is read a last time, for what started in between. A release in
//    use after all goes back, and so does every one when that cannot be read.
// 5. The rest are deleted.
// The lock is held from the second step to the fourth, normally a few seconds,
// as an install and the app's start wait for it. Checking and deleting
// gigabytes happens outside it.
// A removal that stops halfway never leaves a broken release in `versions/`.
// What is left outside it is named, and the next cleanup asks again before it
// deletes it.

import { randomBytes } from "node:crypto";
import { chmodSync, lstatSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { appHome } from "./backend-profiles.mjs";
import { acquireDureCliMutationLock, releaseDureCliMutationLock } from "./dure-cli-mutation-lock.mjs";
import { ownedVersionMetadata } from "./dure-cli-promotion.mjs";
import { ReleaseUseUnknownError, readReleaseUses } from "./release-uses.mjs";
import { installedRelease } from "./runtime-diagnostics.mjs";

const LOCK_WAIT_MS = 15_000;
/** Between the move and the last read. A program that was being started from a
 * release as it moved can still show the program before it, or nothing; it
 * shows itself within 30 ms, measured on a Mac with programs it never ran. */
const STARTING_MS = 1_000;
const MAX_METADATA_BYTES = 64 * 1024;
const RELEASE_ID = /^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/;
/** A release on its way out: `.remove.<release>.<8 hex digits>`. */
const HOLDING_PREFIX = ".remove.";
const HOLDING = /^\.remove\.(.+)\.[0-9a-f]{8}$/;

/** This command cannot act on the releases here. */
export class InstalledReleasesError extends Error {
  constructor(code, message, options) {
    super(message, options);
    this.name = "InstalledReleasesError";
    this.code = code;
  }
}

/** The release `current` links to in `versions/`, or null. */
function currentRelease(installRoot) {
  try {
    const current = realpathSync(join(installRoot, "current"));
    return dirname(current) === realpathSync(join(installRoot, "versions")) ? basename(current) : null;
  } catch {
    return null;
  }
}

const pause = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);

/**
 * The installed releases of this account, as the CLI at `cliScriptPath` finds
 * them from its own folder. Only the release `current` names may remove
 * others: an older one would apply older rules. What processes use can be read
 * on Linux and macOS (`processes_naming` in crates/hebbian-process-sampler),
 * and only releases count: a development channel's install has its own hooks,
 * which release-uses.mjs does not read.
 */
export function installedReleaseStore({
  cliScriptPath,
  environment = process.env,
  platform = process.platform,
}) {
  if (platform !== "linux" && platform !== "darwin") {
    throw new InstalledReleasesError(
      "releases_unsupported",
      "Dure can tell which installed releases are in use only on Linux and macOS",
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
  const current = currentRelease(installRoot);
  if (current === null) {
    throw new InstalledReleasesError("releases_current_unreadable", "the installed release could not be read");
  }
  if (current !== basename(own)) {
    throw new InstalledReleasesError(
      "releases_not_current",
      `this dure is ${basename(own)}, but ${current} is installed; run ~/.local/bin/dure`,
    );
  }
  const homeDirectory = environment.HOME || homedir();
  return {
    installRoot,
    release: basename(own),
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
function deleteTree(directory) {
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

/** The releases earlier cleanups took out of `versions/` and did not delete.
 * One that was cut right after its move may have left a whole release here. */
function leftovers({ installRoot }) {
  return readdirSync(installRoot)
    .map((entry) => ({ id: HOLDING.exec(entry)?.[1], folder: join(installRoot, entry) }))
    // Another cleanup can be deleting one as this one looks.
    .map((entry) => ({ ...entry, stat: entry.id && lstatSync(entry.folder, { throwIfNoEntry: false }) }))
    .filter(({ stat }) => stat && isOwnFolder(stat))
    // One cut halfway may have lost its metadata; its id starts with its version.
    .map(({ id, folder }) => ({ id, version: id.split("+", 1)[0], folder, leftover: true }));
}

const unused = ({ uses }) => uses.length === 0;

/** What a use that could not be read leaves unknown; any other error goes on. */
function whatIsUnknown(error) {
  if (error instanceof ReleaseUseUnknownError) return error.what;
  throw error;
}

/** The unused releases that are exactly what Dure installed, with their size,
 * the ones that are not, which stay, and what could not be read when nothing
 * can be said. It reads every byte of them. */
function checkUnused(store, checkFiles, options) {
  const found = { intact: new Map(), changed: [], unknown: null };
  let releases;
  try {
    releases = survey(store, options).releases;
  } catch (error) {
    return { ...found, unknown: whatIsUnknown(error) };
  }
  for (const { id, folder } of releases.filter(unused)) {
    try {
      checkFiles(folder);
      found.intact.set(id, treeBytes(folder));
    } catch {
      found.changed.push(id);
    }
  }
  return found;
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
 * Judge `holdings`, releases that are out of `versions/`, by one more read of
 * what uses them. Nothing can start from them there, so its answer is final:
 * a process that started before the move shows the release's id in its old
 * path or its new one, as both hold it. The `unused` ones can be deleted.
 * `recover` gets each one that is in use, or whose use is `unknown`, and
 * returns what it became in the report.
 */
function judge(store, holdings, recover, options) {
  const outcome = { unused: [], kept: [], misplaced: [], unfinished: [], unknown: null };
  if (holdings.length === 0) return outcome;
  let uses = new Map();
  try {
    uses = readReleaseUses(store, holdings, options);
  } catch (error) {
    outcome.unknown = whatIsUnknown(error);
  }
  for (const holding of holdings) {
    const found = { ...holding, uses: uses.get(holding.id) ?? [] };
    const became = outcome.unknown === null && unused(found) ? { unused: holding } : recover(found, outcome.unknown);
    for (const [list, entry] of Object.entries(became)) outcome[list].push(entry);
  }
  return outcome;
}

/** Delete `holdings`, telling `note` of each one that is gone, so that a
 * cleanup that is cut has noted what it did. Says which went and which did
 * not. What an earlier cleanup left counts as its removal, not as this one's. */
function deleteAll(holdings, removeTree, note) {
  const removed = [];
  const unfinished = [];
  for (const { id, version, folder, leftover, bytes = treeBytes(folder) } of holdings) {
    const reason = removeTree(folder);
    if (reason !== null) {
      unfinished.push({ id, path: folder, reason });
      continue;
    }
    note({ id, version, bytes, leftover });
    if (!leftover) removed.push({ id, version, bytes });
  }
  return { removed, unfinished };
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

/** Take the releases nothing uses out of `versions/`, of the ones `checked`
 * found intact, with the installer's lock held. Returns the report so far and
 * the `unused` releases that can be deleted, the ones an earlier cleanup left
 * among them. */
function takeOutUnused(store, checked, letStartsFinish, options) {
  const nothing = (details) => ({ report: report(store, details), unused: [] });
  if (currentRelease(store.installRoot) !== store.release) {
    return nothing({ unknown: "another release was installed meanwhile, and removes the older ones itself" });
  }
  const earlier = leftovers(store);
  const nothingKnown = (unknown) =>
    nothing({ unknown, unfinished: earlier.map((holding) => leave(holding, unknown).unfinished) });
  if (checked.unknown !== null) return nothingKnown(checked.unknown);
  let now;
  try {
    // The check took a while, so a release may have come into use since.
    now = survey(store, options);
  } catch (error) {
    return nothingKnown(whatIsUnknown(error));
  }
  const { taken, failed } = takeOut(
    store,
    now.releases.filter((release) => unused(release) && checked.intact.has(release.id)),
  );
  const holdings = [...earlier, ...taken.map((release) => ({ ...release, bytes: checked.intact.get(release.id) }))];
  if (holdings.length > 0) letStartsFinish();
  const judged = judge(
    store,
    holdings,
    (release, unknown) => (release.leftover ? leave(release, unknown) : putBack(store, release)),
    options,
  );
  return {
    report: report(store, {
      kept: [...now.releases.filter((release) => !unused(release)), ...judged.kept],
      changed: checked.changed,
      unrecognized: now.unrecognized,
      misplaced: judged.misplaced,
      unfinished: [...judged.unfinished, ...failed],
      unknown: judged.unknown,
    }),
    unused: judged.unused,
  };
}

/**
 * Remove the releases nothing uses. The report names the `removed` ones with
 * their size, the `kept` ones with their uses, the unused ones that are
 * `changed` since Dure installed them, and the folders that are no release.
 * Out of `versions/` but not deleted are the `misplaced` ones, which something
 * uses, and the `unfinished` ones. When a use cannot be read, `unknown` says
 * what and nothing is removed.
 *
 * `note` is told of each release as it is gone, with `leftover` when an earlier
 * cleanup took it out. The rest replace a step in tests.
 */
export function removeUnusedReleases(
  store,
  {
    note = () => {},
    checkFiles = ownedVersionMetadata,
    letStartsFinish = () => pause(STARTING_MS),
    deleteTree: removeTree = deleteTree,
    ...options
  } = {},
) {
  const checked = checkUnused(store, checkFiles, options);
  const lock = lockStore(store);
  let outcome;
  try {
    outcome = takeOutUnused(store, checked, letStartsFinish, options);
  } finally {
    releaseDureCliMutationLock(lock);
  }
  const { removed, unfinished } = deleteAll(outcome.unused, removeTree, note);
  return { ...outcome.report, removed, unfinished: [...outcome.report.unfinished, ...unfinished] };
}

/** Every installed release with its size and uses, changing nothing. */
export function listInstalledReleases(store, options) {
  const { releases, unrecognized } = survey(store, options);
  return {
    installRoot: store.installRoot,
    releases: releases.map((release) => ({
      ...release,
      bytes: treeBytes(release.folder),
    })),
    unrecognized,
  };
}
