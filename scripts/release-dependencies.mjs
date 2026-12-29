#!/usr/bin/env node
// Compiled crates that one release of main hands to the next (#2866). A
// release builds on a fresh VM, where Cargo would compile every crate again,
// though most of them rarely change. A release of main keeps its Cargo outputs
// as an artifact of its own run, with the commit they were built from, and the
// next release starts from them: Cargo compiles what changed since.
//
// A fresh checkout gives every file a new time, which Cargo takes for a
// change. So the files that are the same as at that commit get an old time
// first; the others keep theirs. Without the commit, every file keeps its
// checkout time, and Cargo compiles all of Dure's own crates again. An archive
// built with another C compiler, linker or SDK, which Cargo does not compare,
// is not used at all. The archive leaves out the programs that take the
// release version: every release compiles them anyway.
//
// Only an artifact of a release.yml dispatch on protected main that built its
// workflow commit is used, never a cache entry: any job that runs on main can
// write the repository's caches, and only the jobs of a release run write that
// run's artifacts.
//
//   find <artifact>                 the newest such run that keeps it, as step outputs
//   pack <archive> <workspace>...   the units the workspaces' builds use and their commit, as a tar archive
//   unpack <archive> <workspace>... the archive into their Cargo targets, whole targets or none, then the files' times
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { gitHubApi } from "./lib/github-api.mjs";
import { mainReleaseRunRefusal, releaseSelectionReader } from "./lib/release-version-floor.mjs";

// Release runs searched for an artifact, newest first.
const RUNS = 30;
// The folders of a Cargo profile that hold the entries of its compiled units.
const UNIT_FOLDERS = [".fingerprint", "build", "deps"];
// A profile folder is found this many levels below a Cargo target at most, as
// in hmux/target/remote-agent-tools-build/<triple>/release.
const PROFILE_DEPTH = 4;
const WORKSPACE = /^[A-Za-z0-9_-]+(?:\/[A-Za-z0-9_-]+)*$/;
const ARTIFACT = /^release-dependencies-[a-z0-9_-]+$/;
// Cargo names a unit's entries <crate>-<16 hex digits>: its fingerprint and
// build-script folders so, its compiled files with an extension after that,
// and a library's files with a lib prefix.
const UNIT_ENTRY = /^(.+)-([0-9a-f]{16})(?:\..*)?$/;
// The archive's record of the commit its units were built from.
const RECORD = "release-dependencies.json";
const COMMIT = /^[0-9a-f]{40}$/;
// What a file the same as at that commit is given: older than every unit.
const SETTLED = new Date("2000-01-01T00:00:00Z");
// The packages that take the release version, which a release always compiles.
const PROGRAMS = new Set(
  JSON.parse(fs.readFileSync(new URL("./lib/release-cargo-workspaces.json", import.meta.url), "utf8")).flatMap(
    (workspace) => workspace.versionedPackages,
  ),
);

/**
 * What a build here uses besides rustc, which Cargo compares itself: the C
 * compiler, which also drives the link, the linker on Linux and the SDK on
 * macOS, by their versions. A runner image changes them less often than it
 * changes its own name.
 */
export function buildToolchain(read = (command, args) => execFileSync(command, args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: 30_000 })) {
  const version = (command, args) => {
    try {
      return read(command, args).trim().split("\n")[0];
    } catch {
      return `no ${command}`;
    }
  };
  const tools = [`${process.platform} ${process.arch}`, version("cc", ["--version"])];
  if (process.platform === "darwin")
    tools.push(`SDK ${version("xcrun", ["--show-sdk-version"])} ${version("xcrun", ["--show-sdk-build-version"])}`);
  else tools.push(version("ld", ["--version"]));
  return tools.join("; ");
}

/**
 * The names a workspace's own crates give their Cargo outputs: every package
 * that comes from a path, by Cargo.lock, and every target of a member, by
 * `cargo metadata --no-deps`.
 */
export function ownCrateNames({ lockfile, metadata }) {
  const names = new Set();
  const add = (name) => {
    names.add(name);
    names.add(name.replaceAll("-", "_"));
  };
  for (const block of lockfile.split(/^\[\[package\]\]$/m).slice(1)) {
    const name = /^name = "([^"]+)"$/m.exec(block)?.[1];
    if (name && !/^source = /m.test(block)) add(name);
  }
  for (const pkg of metadata.packages ?? []) {
    add(pkg.name);
    for (const target of pkg.targets ?? []) add(target.name);
  }
  return names;
}

function isOwn(crate, own) {
  return own.has(crate) || (crate.startsWith("lib") && own.has(crate.slice(3)));
}

const isDirectory = (folder) => fs.statSync(folder, { throwIfNoEntry: false })?.isDirectory() === true;

/**
 * The folder of every package a tracked Cargo.toml under `root` declares, by
 * name; a name two of them declare has none, nor has any outside a checkout.
 */
function packageFolders(root) {
  const folders = new Map();
  let manifests;
  try {
    manifests = paths(git(root, ["ls-files", "-z", "--", "Cargo.toml", "*/Cargo.toml"]));
  } catch {
    return folders;
  }
  for (const manifest of manifests) {
    const section = /^\[package\][ \t]*$([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(fs.readFileSync(path.join(root, manifest), "utf8"));
    const name = section && /^name\s*=\s*"([^"]+)"/m.exec(section[1])?.[1];
    if (name) folders.set(name, folders.has(name) ? undefined : path.join(root, path.dirname(manifest)));
  }
  return folders;
}

/** The profile folders under `target`, relative to `root`: those with Cargo's .fingerprint. */
function profileFolders(root, target) {
  const profiles = [];
  const visit = (folder, depth) => {
    const absolute = path.join(root, folder);
    if (isDirectory(path.join(absolute, ".fingerprint"))) {
      profiles.push(folder);
      return;
    }
    if (depth === 0) return;
    for (const child of fs.readdirSync(absolute, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (child.isDirectory()) visit(path.join(folder, child.name), depth - 1);
    }
  };
  if (isDirectory(path.join(root, target))) visit(target, PROFILE_DEPTH);
  return profiles;
}

// Cargo writes each fingerprint of a unit as <name> with its hash, 16 hex
// digits of the number's little-endian bytes, and <name>.json, whose "deps"
// list the fingerprint numbers of the units it was built from. The numbers
// are read as text: they don't fit a JavaScript number.
function fingerprintHash(number) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64LE(BigInt(number));
  return bytes.toString("hex");
}
function unitFingerprints(folder) {
  const hashes = [];
  const dependencies = [];
  const targets = [];
  let time = 0;
  for (const file of fs.readdirSync(folder).filter((name) => name.endsWith(".json"))) {
    const hashFile = path.join(folder, file.slice(0, -".json".length));
    hashes.push(fs.readFileSync(hashFile, "utf8").trim());
    targets.push(file.slice(0, -".json".length));
    time = Math.max(time, fs.statSync(hashFile).mtimeMs);
    const list = /"deps":\[((?:\[[^\]]*\],?)*)\]/.exec(fs.readFileSync(path.join(folder, file), "utf8"))?.[1] ?? "";
    for (const [, number] of list.matchAll(/\[\d+,"[^"]*",(?:true|false),(\d+)\]/g)) dependencies.push(fingerprintHash(number));
  }
  return { hashes, dependencies, targets: targets.sort().join(" "), time };
}

/** The files a rustc dep-info file names, as written: relative to the workspace, or whole. */
export function depInfoFiles(text) {
  const files = new Set();
  for (const line of text.split("\n")) {
    if (line.startsWith("#")) continue;
    const colon = line.search(/:(?:\s|$)/);
    if (colon < 0) continue;
    for (const file of line.slice(colon + 1).trim().split(/(?<!\\) +/)) {
      if (file !== "") files.add(file.replaceAll("\\ ", " "));
    }
  }
  return files;
}

/**
 * Whether Cargo would take one of the workspace's own units as built from its
 * files as they are now, as it would when they are unchanged: none that rustc
 * read for it is newer than the start of its compilation, the time Cargo gives
 * its dep-info file. A file changed during the build, even back to what the
 * commit holds, makes Cargo compile the unit again, and so leaves it out.
 */
function builtFromCurrentFiles(root, unit, folders) {
  if (unit.targets.split(" ").every((name) => name.startsWith("run-"))) return ranOnCurrentFiles(root, unit, folders);
  const fingerprint = path.join(root, unit.profile, ".fingerprint", `${unit.crate}-${unit.id}`);
  const starts = fs.readdirSync(fingerprint).filter((name) => name.startsWith("dep-"));
  if (starts.length === 0) return false;
  const start = Math.min(...starts.map((name) => fs.statSync(path.join(fingerprint, name)).mtimeMs));
  const lists = [];
  for (const folder of ["deps", "build"]) {
    const units = path.join(root, unit.profile, folder);
    if (!isDirectory(units)) continue;
    for (const entry of fs.readdirSync(units)) {
      if (UNIT_ENTRY.exec(entry)?.[2] !== unit.id) continue;
      const file = path.join(units, entry);
      if (entry.endsWith(".d")) lists.push(file);
      else if (isDirectory(file))
        lists.push(...fs.readdirSync(file).filter((name) => name.endsWith(".d")).map((name) => path.join(file, name)));
    }
  }
  if (lists.length === 0) return false;
  for (const list of lists) {
    for (const file of depInfoFiles(fs.readFileSync(list, "utf8"))) {
      const time = fs.statSync(path.resolve(root, unit.workspace, file), { throwIfNoEntry: false })?.mtimeMs;
      if (time === undefined || time > start) return false;
    }
  }
  return true;
}

/**
 * The same for a build script's run, which has no dep-info file: Cargo runs a
 * script again when a file it watches is newer than the output of its last
 * run, or gone. The paths it records are relative to the package's folder,
 * or whole. A script that watches a folder is run again.
 */
function ranOnCurrentFiles(root, unit, folders) {
  const folder = path.join(root, unit.profile, ".fingerprint", `${unit.crate}-${unit.id}`);
  const output = fs.statSync(path.join(root, unit.profile, "build", `${unit.crate}-${unit.id}`, "output"), {
    throwIfNoEntry: false,
  })?.mtimeMs;
  if (output === undefined) return false;
  for (const target of unit.targets.split(" ")) {
    let local;
    try {
      local = JSON.parse(fs.readFileSync(path.join(folder, `${target}.json`), "utf8")).local;
    } catch {
      return false;
    }
    for (const entry of Array.isArray(local) ? local : []) {
      const watched = entry?.RerunIfChanged?.paths;
      if (!Array.isArray(watched)) continue;
      for (const file of watched) {
        if (typeof file !== "string") return false;
        const base = path.isAbsolute(file) ? "" : folders.get(unit.crate);
        if (base === undefined) return false;
        const stat = fs.statSync(path.resolve(base, file), { throwIfNoEntry: false });
        if (!stat || stat.isDirectory() || stat.mtimeMs > output) return false;
      }
    }
  }
  return true;
}

/**
 * The entries of the units under `targets`, relative to `root`, that the
 * workspaces' builds use, by Cargo's fingerprints. They start from the newest
 * unit of each target of an own crate in each profile: Cargo gives a crate a
 * new unit only when its version, features or dependencies change, so an older
 * one is left from before such a change. With what those were built from,
 * directly or through other units, that is all a build used; a version an
 * update replaced, the outputs of an earlier toolchain, final programs,
 * bundles and incremental state are left behind. So is an own unit Cargo would
 * compile again (see builtFromCurrentFiles), and every unit of `programs`.
 * Builds of the same crates in two folders, such as Hmux's runtime and its SSH
 * host programs, give a unit one fingerprint in both, and each build reads
 * only its own folder: a unit is kept in every folder that holds it.
 * `folders` names own packages' folders, for what their build scripts watch.
 */
export function dependencyEntries(root, targets, own, { folders = new Map(), programs = new Set() } = {}) {
  const units = [];
  const byHash = new Map();
  for (const target of targets) {
    for (const profile of profileFolders(root, target)) {
      const fingerprints = path.join(root, profile, ".fingerprint");
      for (const name of fs.readdirSync(fingerprints).sort()) {
        const match = UNIT_ENTRY.exec(name);
        const folder = path.join(fingerprints, name);
        if (!match || !isDirectory(folder)) continue;
        let fingerprint;
        try {
          fingerprint = unitFingerprints(folder);
        } catch {
          continue;
        }
        const unit = { profile, workspace: path.dirname(target), crate: match[1], id: match[2], own: isOwn(match[1], own), ...fingerprint };
        units.push(unit);
        for (const hash of fingerprint.hashes) byHash.set(hash, [...(byHash.get(hash) ?? []), unit]);
      }
    }
  }
  const newest = new Map();
  for (const unit of units) {
    const key = `${unit.profile}\0${unit.crate}\0${unit.targets}`;
    if (unit.own && !(newest.get(key)?.time >= unit.time)) newest.set(key, unit);
  }
  const reached = new Set(newest.values());
  const pending = [...reached];
  while (pending.length > 0) {
    for (const hash of pending.pop().dependencies) {
      for (const unit of byHash.get(hash) ?? []) {
        if (!reached.has(unit)) {
          reached.add(unit);
          pending.push(unit);
        }
      }
    }
  }
  const kept = new Map();
  for (const unit of reached) {
    if (programs.has(unit.crate) || (unit.own && !builtFromCurrentFiles(root, unit, folders))) continue;
    if (!kept.has(unit.profile)) kept.set(unit.profile, new Set());
    kept.get(unit.profile).add(unit.id);
  }
  const entries = [];
  for (const [profile, ids] of kept) {
    for (const units of UNIT_FOLDERS) {
      const folder = path.join(root, profile, units);
      if (!isDirectory(folder)) continue;
      for (const entry of fs.readdirSync(folder).sort()) {
        const match = UNIT_ENTRY.exec(entry);
        if (match && ids.has(match[2]) && !fs.lstatSync(path.join(folder, entry)).isSymbolicLink())
          entries.push(path.join(profile, units, entry));
      }
    }
  }
  return entries.sort();
}

function git(root, args) {
  return execFileSync("git", args, {
    cwd: root,
    encoding: "utf8",
    env: withoutLocalGitOverrides(),
    maxBuffer: 256 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 120_000,
  });
}
const paths = (output) => output.split("\0").filter(Boolean);

function workspaceNames(root, workspace) {
  const manifest = path.join(root, workspace, "Cargo.toml");
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1", "--manifest-path", manifest], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      stdio: ["ignore", "pipe", "inherit"],
    }),
  );
  return ownCrateNames({ lockfile: fs.readFileSync(path.join(root, workspace, "Cargo.lock"), "utf8"), metadata });
}

/**
 * Writes the units the workspaces' builds use to `archive`, with the commit
 * they were built from and the files that differed from it then; returns how
 * many entries it holds.
 */
export function pack(
  archive,
  workspaces,
  { root = process.cwd(), names = workspaceNames, programs = PROGRAMS, toolchain = buildToolchain() } = {},
) {
  const own = new Set(workspaces.flatMap((workspace) => [...names(root, workspace)]));
  const targets = workspaces.map((workspace) => `${workspace}/target`);
  const entries = dependencyEntries(root, targets, own, { folders: packageFolders(root), programs });
  if (entries.length === 0) {
    console.log("No compiled crates to keep");
    return 0;
  }
  const record = {
    commit: git(root, ["rev-parse", "HEAD"]).trim(),
    changed: paths(git(root, ["diff", "--name-only", "-z", "--no-renames", "HEAD"])),
    toolchain,
  };
  fs.mkdirSync(path.dirname(archive), { recursive: true });
  const listing = fs.mkdtempSync(`${archive}.`);
  try {
    fs.writeFileSync(path.join(listing, RECORD), `${JSON.stringify(record)}\n`);
    fs.writeFileSync(path.join(listing, "entries"), `${entries.join("\n")}\n`);
    execFileSync("tar", ["-cf", archive, "-C", root, "-T", path.join(listing, "entries")], { stdio: "inherit" });
    execFileSync("tar", ["-rf", archive, "-C", listing, RECORD], { stdio: "inherit" });
  } finally {
    fs.rmSync(listing, { recursive: true, force: true });
  }
  const megabytes = Math.round(fs.statSync(archive).size / (1024 * 1024));
  console.log(`Kept ${entries.length} entries of compiled crates in ${megabytes} MB, built from ${record.commit} with ${toolchain}`);
  return entries.length;
}

/**
 * Gives every tracked file under `root` that is the same as when the archive's
 * units were built an old time, so Cargo takes it as unchanged; returns how
 * many. The same means: not changed between the archive's commit and this
 * checkout, not changed in this checkout, and not among the files that
 * differed from that commit when the units were built. Every other file gets
 * the time now, and Cargo compiles what reads it; so does a file a tracked
 * link leads to, as Cargo reads it through a link that may have led elsewhere
 * then. Without a record, with a commit this checkout cannot be compared with,
 * with another .gitattributes, which changes how files are checked out, or a
 * changed link, every file keeps its time.
 */
export function settleFileTimes(root, record, { log = console.log, fetch = true } = {}) {
  const commit = record?.commit;
  if (
    typeof commit !== "string" ||
    !COMMIT.test(commit) ||
    !Array.isArray(record.changed) ||
    !record.changed.every((file) => typeof file === "string")
  ) {
    log("Every file keeps its checkout time: the archive does not say which commit its units were built from");
    return 0;
  }
  let top;
  let changed;
  let files;
  try {
    top = git(root, ["rev-parse", "--show-toplevel"]).trim();
    // Only the checkout whose top `root` is: never a repository around it.
    if (top !== fs.realpathSync(root)) throw new Error(`${root} is not the top of a checkout`);
    try {
      git(top, ["cat-file", "-e", `${commit}^{commit}`]);
    } catch (error) {
      // A shallow checkout, as a Linux job's is, has only its own commit.
      if (!fetch || git(top, ["rev-parse", "--is-shallow-repository"]).trim() !== "true") throw error;
      git(top, ["fetch", "--quiet", "--no-tags", "--depth=1", "origin", commit]);
    }
    changed = new Set([
      ...record.changed,
      ...paths(git(top, ["diff", "--name-only", "-z", "--no-renames", commit, "HEAD"])),
      ...paths(git(top, ["diff", "--name-only", "-z", "--no-renames", "HEAD"])),
    ]);
    files = paths(git(top, ["ls-files", "-z", "--full-name"]));
  } catch {
    log(`Every file keeps its checkout time: this checkout cannot be compared with ${commit}`);
    return 0;
  }
  if ([...changed].some((file) => path.posix.basename(file) === ".gitattributes")) {
    log(`Every file keeps its checkout time: .gitattributes changed since ${commit}`);
    return 0;
  }
  const linked = [];
  for (const file of files) {
    const absolute = path.join(top, file);
    if (!fs.lstatSync(absolute, { throwIfNoEntry: false })?.isSymbolicLink()) continue;
    if (changed.has(file)) {
      log(`Every file keeps its checkout time: the link ${file} changed since ${commit}, and may lead outside the checkout`);
      return 0;
    }
    try {
      linked.push(fs.realpathSync(absolute));
    } catch {
      // A link that leads nowhere leads to no file.
    }
  }
  // Not rounded down: a unit built within the last second must not look newer.
  const now = new Date();
  let settled = 0;
  let renewed = 0;
  for (const file of files) {
    const absolute = path.join(top, file);
    const stat = fs.lstatSync(absolute, { throwIfNoEntry: false });
    if (!stat || stat.isDirectory()) continue;
    if (changed.has(file) || linked.some((target) => absolute === target || absolute.startsWith(`${target}${path.sep}`))) {
      fs.lutimesSync(absolute, now, now);
      renewed++;
    } else {
      fs.lutimesSync(absolute, SETTLED, SETTLED);
      settled++;
    }
  }
  try {
    // Git's index still holds the checkout's times; without this, every git
    // status would read all the files again to see that they are unchanged.
    git(top, ["update-index", "-q", "--refresh"]);
  } catch {
    // Git then reads them itself.
  }
  log(`${settled} files are as at ${commit} and get the old time; ${renewed} others get the time now`);
  return settled;
}

/**
 * Puts `archive` into the workspaces' Cargo targets, which must not exist yet,
 * then gives the unchanged files their old time (see settleFileTimes). An
 * archive built with another toolchain is left out. An archive with anything
 * outside the targets (and any explicitly `allowed` sibling workspace targets,
 * left behind when unpacking one workspace from a combined fallback archive)
 * besides its record is refused whole. It is extracted beside the archive
 * first, and each target moves into place only once all of it is there, so a
 * failed or stopped extraction leaves no target behind: Cargo then compiles
 * every crate, as without it.
 */
export function unpack(
  archive,
  workspaces,
  { root = process.cwd(), run = execFileSync, settle = settleFileTimes, toolchain = buildToolchain(), allowed = [] } = {},
) {
  const targets = workspaces.map((workspace) => `${workspace}/target`);
  const allowedTargets = [...new Set([...workspaces, ...allowed])].map((workspace) => `${workspace}/target`);
  const present = targets.filter((target) => fs.existsSync(path.join(root, target)));
  if (present.length > 0) {
    console.log(`Not unpacking compiled dependencies: ${present.join(", ")} exists already`);
    return false;
  }
  const members = run("tar", ["-tf", archive], { encoding: "utf8", maxBuffer: 512 * 1024 * 1024 })
    .split("\n")
    .filter(Boolean);
  const outside = members.find(
    (member) =>
      member !== RECORD &&
      (member.split("/").includes("..") || !allowedTargets.some((target) => member.startsWith(`${target}/`))),
  );
  if (outside !== undefined) throw new Error(`the archive holds ${outside}, outside the Cargo targets`);
  const staging = fs.mkdtempSync(path.join(path.dirname(path.resolve(archive)), "unpacked-"));
  let record = null;
  try {
    run("tar", ["-xf", archive, "-C", staging], { stdio: "inherit" });
    try {
      record = JSON.parse(fs.readFileSync(path.join(staging, RECORD), "utf8"));
    } catch {
      record = null;
    }
    if (record?.toolchain !== toolchain) {
      console.log(
        `Not unpacking compiled dependencies: they were built with ${record?.toolchain ?? "an unnamed toolchain"}, this job has ${toolchain}`,
      );
      return false;
    }
    for (const target of targets) {
      if (!fs.existsSync(path.join(staging, target))) continue;
      fs.mkdirSync(path.dirname(path.join(root, target)), { recursive: true });
      fs.renameSync(path.join(staging, target), path.join(root, target));
    }
  } finally {
    fs.rmSync(staging, { recursive: true, force: true });
  }
  console.log(`Unpacked ${members.length} entries of compiled crates`);
  settle(root, record);
  return true;
}

function selectionReader(repository) {
  return releaseSelectionReader((runId, directory) =>
    execFileSync("gh", ["run", "download", runId, "--repo", repository, "--name", "release-selection", "--dir", directory], {
      stdio: ["ignore", "inherit", "inherit"],
      timeout: 120_000,
    }),
  );
}

/**
 * Why the release run `run` may not hand on its compiled dependencies, or
 * null. It must be a release.yml dispatch on protected main (see
 * mainReleaseRunRefusal) whose release-selection record, which its source job
 * wrote before anything compiled, says it built main's own code: its workflow
 * commit, or a commit in that commit's history, as a Beta builds main's newest
 * checked commit (#2866); not another source.
 */
function producerRefusal(run, { read, readSelection, repository, workflowSha }) {
  const why = mainReleaseRunRefusal(run, { read, repository, workflowSha });
  if (why !== null) return why;
  let record;
  try {
    record = readSelection(String(run.id));
  } catch {
    return "its release-selection record cannot be read";
  }
  if (String(record?.runId) !== String(run.id) || record.workflowSha !== run.head_sha || !COMMIT.test(record.sourceSha ?? ""))
    return "its release-selection record is not of a release of its own workflow commit";
  if (record.sourceSha !== run.head_sha && read(`repos/${repository}/compare/${record.sourceSha}...${run.head_sha}`)?.status !== "ahead")
    return "its source is not in its workflow commit's history";
  return null;
}

/**
 * The newest release run of main, other than `runId`, that keeps the artifact
 * `name` (or one of `fallbacks`, checked in order when no run keeps `name`),
 * as { runId, artifactId } (plus `fallback: true` when a fallback matched), or
 * null. See producerRefusal for which runs count: nothing a pull request,
 * another workflow or another source built is ever used. `read` reads GitHub's
 * REST API, `readSelection` a run's release-selection record; both throw when
 * they cannot.
 */
export function releaseDependencies({
  name,
  fallbacks = [],
  read,
  readSelection,
  repository,
  runId,
  workflowSha,
  log = console.log,
}) {
  const runs = read(
    `repos/${repository}/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main&per_page=${RUNS}`,
  )?.workflow_runs;
  if (!Array.isArray(runs)) throw new Error("the release run listing is not a list");
  const candidates = [name, ...fallbacks];
  for (let index = 0; index < candidates.length; index++) {
    const candidate = candidates[index];
    for (const run of runs) {
      const id = String(run?.id);
      if (id === String(runId) || !/^[1-9]\d*$/.test(id)) continue;
      const artifacts = read(`repos/${repository}/actions/runs/${id}/artifacts?name=${encodeURIComponent(candidate)}`)?.artifacts;
      const artifact = Array.isArray(artifacts)
        ? artifacts.find((entry) => entry?.name === candidate && entry.expired === false && String(entry.workflow_run?.id) === id)
        : undefined;
      if (!artifact || !/^[1-9]\d*$/.test(String(artifact.id))) continue;
      const why = producerRefusal(run, { read, readSelection, repository, workflowSha });
      if (why !== null) {
        log(`Not using ${candidate} of run ${id}: ${why}`);
        continue;
      }
      log(`Using ${candidate} of release run ${id}`);
      return index === 0
        ? { runId: id, artifactId: String(artifact.id) }
        : { runId: id, artifactId: String(artifact.id), fallback: true };
    }
  }
  log(`No release run of main keeps ${candidates.join(" or ")}; Cargo compiles every crate`);
  return null;
}

function workspaceArguments(values) {
  if (values.length === 0) throw new Error("name at least one Cargo workspace");
  for (const value of values) {
    if (!WORKSPACE.test(value)) throw new Error(`not a workspace folder below this one: ${value}`);
  }
  return values;
}

function parseUnpackArguments(args) {
  const split = args.indexOf("--allow");
  if (split === -1) return { workspaces: workspaceArguments(args), allowed: [] };
  return {
    workspaces: workspaceArguments(args.slice(0, split)),
    allowed: workspaceArguments(args.slice(split + 1)),
  };
}

function main([command, ...args]) {
  if (command === "find" && args.length >= 1 && args.every((name) => ARTIFACT.test(name))) {
    const repository = process.env.GITHUB_REPOSITORY;
    const found = releaseDependencies({
      name: args[0],
      fallbacks: args.slice(1),
      read: gitHubApi,
      readSelection: selectionReader(repository),
      repository,
      runId: process.env.GITHUB_RUN_ID,
      workflowSha: process.env.GITHUB_SHA,
    });
    if (found) {
      fs.appendFileSync(
        process.env.GITHUB_OUTPUT,
        `run-id=${found.runId}\nartifact-id=${found.artifactId}\n${found.fallback ? "fallback=true\n" : ""}`,
      );
    }
  } else if (command === "pack" && args.length >= 2) {
    pack(args[0], workspaceArguments(args.slice(1)));
  } else if (command === "unpack" && args.length >= 2) {
    const { workspaces, allowed } = parseUnpackArguments(args.slice(1));
    unpack(args[0], workspaces, { allowed });
  } else {
    throw new Error(
      "usage: release-dependencies.mjs find <release-dependencies-…> [fallback...] | pack <archive> <workspace>... | unpack <archive> <workspace>... [--allow <workspace>...]",
    );
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
