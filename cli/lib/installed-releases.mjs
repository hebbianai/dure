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
// 3. Every unused folder is set aside: renamed out of `versions/`, where
//    nothing can start from it any more.
// 4. Every use is read again, for what started in between. A release in use
//    after all goes back, and so does every one when that cannot be read.
// 5. What was set aside long enough ago, and nothing uses by that same read, is
//    deleted. On a Mac that is ten minutes, so a later cleanup does it: how
//    long a program that is starting stays unseen there depends on the load,
//    and no short wait is sure to be longer. Until then the release is whole,
//    and any cleanup that finds it in use puts it back.
// The lock is held from the second step to the fourth, normally a few seconds,
// as an install and the app's start wait for it. Checking and deleting
// gigabytes happens outside it.
// A deletion that stops halfway never leaves a broken release in `versions/`.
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
/** Between the move and the read after it. A program that was being started from
 * a release as it moved can still show the program before it, or nothing. Most
 * show themselves by then, so that their release goes back at once. */
const STARTING_MS = 1_000;
/** How long a release lies aside before a cleanup deletes it. The longest a
 * starting program stayed unseen on a Mac was 575 ms, at background priority;
 * on Linux it is in the process list by its program from the start. */
const ASIDE_MS = Object.freeze({ darwin: 10 * 60_000, linux: 0 });
const MAX_METADATA_BYTES = 64 * 1024;
const RELEASE_ID = /^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/;
/** A release outside `versions/`: set aside whole, as `.aside.<release>.<when, in
 * seconds, 8 hex digits>`, or being deleted, as `.remove.<release>.<8 hex digits>`,
 * so that some of it may be gone. `.gone.<release>.<8 hex digits>` is one that
 * a removal of the backend found unused once it was set aside: only deleting it
 * is left, and that needs no release that works (`HOST_LEFTOVERS_SCRIPT`). */
const OUTSIDE = /^\.(aside|remove|gone)\.(.+)\.([0-9a-f]{8})$/;
const asideName = (id, at) => `.aside.${id}.${Math.ceil(at / 1000).toString(16).padStart(8, "0")}`;
const removalName = (id, kind = "remove") => `.${kind}.${id}.${randomBytes(4).toString("hex")}`;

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
    asideMs: ASIDE_MS[platform],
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

/** The releases earlier cleanups took out of `versions/`: the ones set aside
 * `since` then, and a `leftover` of each deletion that was cut. */
function outside({ installRoot }) {
  return readdirSync(installRoot)
    .map((entry) => ({ name: OUTSIDE.exec(entry), folder: join(installRoot, entry) }))
    // Another cleanup can be deleting one as this one looks.
    .map((entry) => ({ ...entry, stat: entry.name && lstatSync(entry.folder, { throwIfNoEntry: false }) }))
    .filter(({ stat }) => stat && isOwnFolder(stat))
    .map(({ name: [, state, id, digits], folder }) => {
      // One cut halfway may have lost its metadata; its id starts with its version.
      const release = { id, version: id.split("+", 1)[0], folder };
      return state === "aside"
        ? { ...release, since: Number.parseInt(digits, 16) * 1000, earlier: true }
        : { ...release, leftover: true };
    });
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
 * ones that are not, which stay. It reads every byte of them. */
function checkUnchanged(releases, checkFiles = ownedVersionMetadata) {
  const intact = new Set();
  const changed = [];
  for (const { id, folder } of releases) {
    try {
      checkFiles(folder);
      intact.add(id);
    } catch {
      changed.push(id);
    }
  }
  return { intact, changed };
}

/** What a use that could not be read leaves unknown; any other error goes on. */
function whatIsUnknown(error) {
  if (error instanceof ReleaseUseUnknownError) return error.what;
  throw error;
}

/** The unused releases that are exactly what Dure installed, with their size,
 * the ones that are not, which stay, and what could not be read when nothing
 * can be said. */
function checkUnused(store, checkFiles, options) {
  let releases;
  try {
    releases = survey(store, options).releases.filter(unused);
  } catch (error) {
    return { intact: new Map(), changed: [], unknown: whatIsUnknown(error) };
  }
  const { intact, changed } = checkUnchanged(releases, checkFiles);
  const sizes = releases.filter(({ id }) => intact.has(id)).map(({ id, folder }) => [id, treeBytes(folder)]);
  return { intact: new Map(sizes), changed, unknown: null };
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
function setAside({ installRoot }, releases, clock) {
  const aside = [];
  const failed = [];
  for (const { id, version, folder } of releases) {
    const since = clock();
    const place = join(installRoot, asideName(id, since));
    try {
      makeWritable(folder);
      renameSync(folder, place);
      aside.push({ id, version, folder: place, since });
    } catch (error) {
      failed.push({ id, path: folder, reason: error?.code ?? "unreadable" });
    }
  }
  return { aside, failed };
}

/** Which of the `unused` releases outside can be deleted `now`: leftovers, and
 * what has lain aside for long enough, renamed so that nothing takes a half
 * deleted one for a whole release. The others are `waiting`. */
function dueForDeletion({ installRoot, asideMs }, unusedOnes, now) {
  const sorted = { due: [], waiting: [], failed: [] };
  for (const release of unusedOnes) {
    const { id, folder, since, leftover } = release;
    try {
      if (leftover) {
        sorted.due.push(release);
      } else if (since > now + 1000) {
        // The clock was set back: its time starts again.
        const place = join(installRoot, asideName(id, now));
        renameSync(folder, place);
        sorted.waiting.push({ ...release, folder: place, since: now });
      } else if (Math.max(0, now - since) < asideMs) {
        sorted.waiting.push(release);
      } else {
        const place = join(installRoot, removalName(id));
        renameSync(folder, place);
        sorted.due.push({ ...release, folder: place });
      }
    } catch (error) {
      sorted.failed.push({ id, path: folder, reason: error?.code ?? "unreadable" });
    }
  }
  return sorted;
}

/**
 * Judge `holdings`, releases that are out of `versions/`, by one more read of
 * what uses them. Nothing new can start from them there, and a process that
 * was starting as one moved shows the release's id in its old path or its new
 * one, as both hold it. `recover` gets each one that is in use, or whose use is
 * `unknown`, and returns what it became in the report. `isUnused` says which
 * uses count.
 */
function judge(store, holdings, recover, { isUnused = unused, ...options }) {
  const outcome = { unused: [], kept: [], misplaced: [], unfinished: [], waiting: [], unknown: null };
  if (holdings.length === 0) return outcome;
  let uses = new Map();
  try {
    uses = readReleaseUses(store, holdings, options);
  } catch (error) {
    outcome.unknown = whatIsUnknown(error);
  }
  for (const holding of holdings) {
    const found = { ...holding, uses: uses.get(holding.id) ?? [] };
    const became = outcome.unknown === null && isUnused(found) ? { unused: holding } : recover(found, outcome.unknown);
    for (const [list, entry] of Object.entries(became)) outcome[list].push(entry);
  }
  return outcome;
}

/** Delete `holdings`, telling `note` of each one that is gone, so that a
 * cleanup that is cut has noted what it did. Says which went and which did
 * not. What a deletion left that was cut counts as its removal, not as this
 * one's. */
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

/** Put a release that was set aside, and so is whole, back in its place. */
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

/** What a release outside becomes that is in use, or whose use is `unknown`. One
 * set aside earlier was unused then, so it waits for a read that can say. */
function recover(store, release, unknown) {
  if (release.leftover) return leave(release, unknown);
  return unknown !== null && release.earlier ? { waiting: release } : putBack(store, release);
}

/** A waiting release in the report: from when on a cleanup deletes it. */
const waitingEntry = ({ asideMs }, { id, version, folder, since, bytes = treeBytes(folder) }) => ({
  id,
  version,
  bytes,
  path: folder,
  from: new Date(since + asideMs).toISOString(),
});

const report = (store, details) => ({
  installRoot: store.installRoot,
  removed: [],
  waiting: [],
  kept: [],
  changed: [],
  unrecognized: [],
  misplaced: [],
  unfinished: [],
  unknown: null,
  ...details,
});

/** Set the releases nothing uses aside, of the ones `checked` found intact, with
 * the installer's lock held. Returns the report so far and the releases that
 * are `due` for deletion, ones that earlier cleanups set aside among them. */
function setUnusedAside(store, checked, { letStartsFinish, clock, note }, options) {
  const nothing = (details) => ({ report: report(store, details), due: [] });
  const earlier = outside(store);
  const nothingKnown = (unknown) =>
    nothing({
      unknown,
      waiting: earlier.filter(({ leftover }) => !leftover).map((release) => waitingEntry(store, release)),
      unfinished: earlier.filter(({ leftover }) => leftover).map((release) => leave(release, unknown).unfinished),
    });
  if (checked.unknown !== null) return nothingKnown(checked.unknown);
  if (currentRelease(store.installRoot) !== store.release) {
    return nothing({ unknown: "another release was installed meanwhile, and removes the older ones itself" });
  }
  let now;
  try {
    // The check took a while, so a release may have come into use since.
    now = survey(store, options);
  } catch (error) {
    return nothingKnown(whatIsUnknown(error));
  }
  const { aside, failed } = setAside(
    store,
    now.releases.filter((release) => unused(release) && checked.intact.has(release.id)),
    clock,
  );
  const holdings = [...earlier, ...aside.map((release) => ({ ...release, bytes: checked.intact.get(release.id) }))];
  if (holdings.length > 0) letStartsFinish();
  const judged = judge(store, holdings, (release, unknown) => recover(store, release, unknown), options);
  const judgedAt = clock();
  // One that went back because a use could not be read says nothing.
  for (const { id, version, uses } of judged.unknown === null ? judged.kept : []) {
    const { since } = holdings.find((holding) => holding.id === id);
    note({ id, version, uses, backAfterMs: Math.max(0, judgedAt - since) });
  }
  const sorted = dueForDeletion(store, judged.unused, judgedAt);
  return {
    report: report(store, {
      kept: [...now.releases.filter((release) => !unused(release)), ...judged.kept],
      changed: checked.changed,
      unrecognized: now.unrecognized,
      waiting: [...judged.waiting, ...sorted.waiting].map((release) => waitingEntry(store, release)),
      misplaced: judged.misplaced,
      unfinished: [...judged.unfinished, ...failed, ...sorted.failed],
      unknown: judged.unknown,
    }),
    due: sorted.due,
  };
}

/**
 * Remove the releases nothing uses. The report names the `removed` ones with
 * their size, the ones `waiting` aside for a later cleanup, the `kept` ones
 * with their uses, the unused ones that are `changed` since Dure installed
 * them, and the folders that are no release. Also out of `versions/` are the
 * `misplaced` ones, which something uses, and the `unfinished` ones. When a use
 * cannot be read, `unknown` says what and nothing is removed.
 *
 * `note` is told of each release as it is gone, with `leftover` when an earlier
 * deletion was cut, and of each one that went back because something uses it,
 * `backAfterMs` after it was set aside: more than a moment says that the read
 * right after the move missed that use. The rest replace a step in tests.
 */
export function removeUnusedReleases(
  store,
  {
    note = () => {},
    checkFiles = ownedVersionMetadata,
    letStartsFinish = () => pause(STARTING_MS),
    clock = Date.now,
    deleteTree: removeTree = deleteTree,
    ...options
  } = {},
) {
  const checked = checkUnused(store, checkFiles, options);
  const lock = lockStore(store);
  let outcome;
  try {
    outcome = setUnusedAside(store, checked, { letStartsFinish, clock, note }, options);
  } finally {
    releaseDureCliMutationLock(lock);
  }
  const { removed, unfinished } = deleteAll(outcome.due, removeTree, note);
  return { ...outcome.report, removed, unfinished: [...outcome.report.unfinished, ...unfinished] };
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
 * release in use works, and a removal that stopped can go on with it. Also what
 * earlier cleanups set aside goes, and nothing waits for a later one, as nobody
 * is left here to run it. The report is `removeUnusedReleases`'s; `kept` has for
 * each what keeps it. `lock` is the installer's, held by the caller.
 */
export function removeReleasesWithBackend(
  store,
  {
    lock,
    checkFiles = ownedVersionMetadata,
    letStartsFinish = () => pause(STARTING_MS),
    clock = Date.now,
    deleteTree: removeTree = deleteTree,
    ...options
  },
) {
  const { installRoot } = store;
  const isOwn = ({ id }) => id === store.release;
  const keeps = ({ uses }, changed = false) => {
    const processes = otherProcesses(uses);
    const stays = staysWithoutBackend({ uses, changed });
    return stays === null && processes.length === 0
      ? null
      : [...(stays?.uses ?? []), ...(processes.length > 0 ? [{ use: "process", by: processes }] : [])];
  };
  const isUnused = (release) => keeps(release) === null;
  const outcome = { removed: [], kept: [], waiting: [], misplaced: [], unfinished: [], unknown: null };
  const add = ({ unknown = null, ...lists }) => {
    for (const [list, entries] of Object.entries(lists)) outcome[list]?.push(...entries);
    outcome.unknown ??= unknown;
  };
  const ended = () => {
    const kept = outcome.kept.map(({ id, version, folder, uses }) => ({ id, version, folder, uses: keeps({ uses }) ?? [] }));
    return report(store, { ...outcome, kept, waiting: outcome.waiting.map((release) => waitingEntry(store, release)) });
  };
  /** Ends `holdings` as far as nothing uses them. `from` is where the reader of
   * what uses them is now. */
  const end = (holdings, from = store) => {
    if (holdings.length === 0) return;
    // Also for an earlier cleanup's: that one may have been cut right after the move.
    letStartsFinish();
    const { unused: due, ...judged } = judge(from, holdings, (release, unknown) => recover(store, release, unknown), {
      ...options,
      isUnused,
    });
    add(judged);
    for (const release of due) {
      // Seen unused once nothing can start from it: from here on it only goes.
      const folder = join(installRoot, removalName(release.id, "gone"));
      renameSync(release.folder, folder);
      // One that an earlier cleanup had left counts too: the plan named it.
      const { unfinished } = deleteAll([{ ...release, folder }], removeTree, ({ id, version, bytes }) =>
        outcome.removed.push({ id, version, bytes }));
      add({ unfinished });
    }
  };
  const take = (releases) => {
    const { aside, failed } = setAside(store, releases, clock);
    const own = aside.find(isOwn);
    end(aside, own && { ...store, controlPlane: join(own.folder, "bin", basename(store.controlPlane)) });
    add({ unfinished: failed });
  };

  end(outside(store));
  if (outcome.unknown !== null) return ended();
  // What went back is installed again, and is looked at with the others.
  outcome.kept = [];
  let now;
  try {
    now = survey(store, options);
  } catch (error) {
    add({ unknown: whatIsUnknown(error) });
    return ended();
  }
  const { intact, changed } = checkUnchanged(now.releases, checkFiles);
  const goes = (release) => keeps(release, !intact.has(release.id)) === null;
  outcome.changed = changed;
  outcome.unrecognized = now.unrecognized;
  add({ kept: now.releases.filter((release) => !goes(release)) });
  take(now.releases.filter((release) => goes(release) && !isOwn(release)));
  if (outcome.unknown !== null || outcome.unfinished.length > 0) return ended();
  take(now.releases.filter((release) => goes(release) && isOwn(release)));
  if (outcome.unknown !== null || outcome.unfinished.some(({ path }) => path === join(installRoot, "versions", store.release))) {
    return ended();
  }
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
 * changed, and what lies outside `versions/`: the releases set aside and
 * `waiting`, which are whole, and the `leftovers` of deletions that were cut.
 * It changes nothing. */
export function listInstalledReleases(store, options) {
  const { releases, unrecognized } = survey(store, options);
  const { intact } = checkUnchanged(releases);
  const out = outside(store);
  const outUses = out.length > 0 ? readReleaseUses(store, out, options) : new Map();
  const listed = out.map((release) => ({ ...release, uses: outUses.get(release.id), bytes: treeBytes(release.folder) }));
  return {
    installRoot: store.installRoot,
    releases: releases.map((release) => ({
      ...release,
      bytes: treeBytes(release.folder),
      changed: !intact.has(release.id),
    })),
    waiting: listed
      .filter(({ leftover }) => !leftover)
      .map((release) => ({ ...waitingEntry(store, release), uses: release.uses })),
    unrecognized,
    leftovers: listed.filter(({ leftover }) => leftover),
  };
}
